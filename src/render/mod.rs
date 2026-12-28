//! Register shared backdrop work at Bevy's native UI pass segments.
mod blur;

use std::{
    collections::HashMap,
    sync::atomic::{AtomicUsize, Ordering},
};

use bevy::{
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
        diagnostic::RecordDiagnostics,
        render_asset::RenderAssets,
        render_phase::ViewSortedRenderPhases,
        render_resource::{Origin3d, PipelineCache, TextureViewId},
        renderer::RenderContext,
        sync_world::RenderEntity,
        texture::GpuImage,
        view::{ExtractedView, ViewTarget},
    },
    ui_render::{TransparentUi, UiPassSegments, UiViewTarget},
};

use crate::{
    GlassBackdropRefresh, GlassLayer, GlassNode,
    group::{GroupMember, GroupSurface, StandaloneMember},
    layer::{LayerBackdrops, LayerKey},
    ui::BackdropImages,
};
use blur::{BlurPipeline, PreparedBlurs};

pub(crate) struct GlassRenderPlugin;

impl Plugin for GlassRenderPlugin {
    fn build(&self, app: &mut App) {
        blur::register_shader(app);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<ExtractedBackdrops>()
            .init_resource::<PreparedBlurs>()
            .init_resource::<BackdropViews>()
            .add_systems(ExtractSchedule, extract_backdrops)
            .add_systems(RenderStartup, blur::initialize)
            .add_systems(
                Render,
                (
                    request_backdrop_pass
                        .after(RenderSystems::PhaseSort)
                        .before(RenderSystems::Prepare),
                    blur::prepare.in_set(RenderSystems::PrepareBindGroups),
                ),
            );
    }
}

#[derive(Default)]
struct Captures {
    order: Vec<LayerKey>,
    next: AtomicUsize,
}

#[derive(Resource, Default)]
pub(super) struct ExtractedBackdrops {
    images: HashMap<LayerKey, BackdropImages>,
    nodes: HashMap<Entity, LayerKey>,
    cameras: HashMap<Entity, Captures>,
}

fn extract_backdrops(
    mut extracted: ResMut<ExtractedBackdrops>,
    cameras: Extract<Query<(&RenderEntity, &BackdropImages)>>,
    nodes: Extract<
        Query<
            (
                Entity,
                &ComputedUiTargetCamera,
                &InheritedVisibility,
                &ComputedNode,
                Option<&CalculatedClip>,
                Option<&StandaloneMember>,
                Has<GroupSurface>,
                Option<&ChildOf>,
            ),
            (
                Or<(With<GlassNode>, With<StandaloneMember>, With<GroupSurface>)>,
                Without<GroupMember>,
            ),
        >,
    >,
    assignments: Extract<Query<&GlassLayer>>,
    layers: Extract<Res<LayerBackdrops>>,
) {
    let ExtractedBackdrops {
        images,
        nodes: assignments_by_node,
        cameras: captures,
    } = &mut *extracted;
    images.clear();
    assignments_by_node.clear();
    for passes in captures.values_mut() {
        passes.order.clear();
        *passes.next.get_mut() = 0;
    }
    for (entity, camera, visible, node, clip, member, group, parent) in &nodes {
        if !visible.get() || node.is_empty() || clip.is_some_and(CalculatedClip::is_fully_clipped) {
            continue;
        }
        let Some(camera) = camera.get() else { continue };
        let Ok((render, base)) = cameras.get(camera) else {
            continue;
        };
        let owner = if let Some(member) = member {
            member.group
        } else if group {
            parent.map_or(entity, ChildOf::parent)
        } else {
            entity
        };
        let layer = assignments.get(owner).ok();
        let key = (render.id(), layer.copied().unwrap_or_default());
        let backdrop = match layer {
            None | Some(GlassLayer(0)) => base,
            _ => {
                let Some(local) = layers.get(camera, layer) else {
                    continue;
                };
                local
            }
        };
        images.entry(key).or_insert_with(|| {
            captures.entry(key.0).or_default().order.push(key);
            backdrop.clone()
        });
        assignments_by_node.insert(entity, key);
    }
    captures.retain(|_, passes| !passes.order.is_empty());
}

#[derive(Resource, Default)]
struct BackdropViews(HashMap<LayerKey, BackdropViewIds>);

#[derive(PartialEq, Eq)]
struct BackdropViewIds {
    origin: UVec2,
    source: TextureViewId,
    downsampled: Option<TextureViewId>,
    vertical: Option<TextureViewId>,
    blurred: TextureViewId,
}

fn request_backdrop_pass(
    mut backdrops: ResMut<ExtractedBackdrops>,
    views: Query<(&ExtractedView, &UiViewTarget)>,
    phases: Res<ViewSortedRenderPhases<TransparentUi>>,
    mut segments: ResMut<UiPassSegments>,
    images: Res<RenderAssets<GpuImage>>,
    mut gpu_views: ResMut<BackdropViews>,
) {
    let ExtractedBackdrops {
        images: captures,
        nodes,
        cameras,
    } = &mut *backdrops;
    gpu_views.0.retain(|key, _| captures.contains_key(key));
    for (view, target) in &views {
        let Some(state) = cameras.get_mut(&target.0) else {
            continue;
        };
        state
            .order
            .retain(|&key| needs_capture(key, &captures[&key], &images, &mut gpu_views));
        if state.order.is_empty() {
            continue;
        }
        // An external base image needs no UI prefix. Run its blur first
        // to avoid interrupting native UI drawing.
        let mut matched = 0;
        if let Some(slot) = state.order.iter().position(|key| !captures[key].live) {
            state.order.swap(0, slot);
            segments.add(view.retained_view_entity, 0, Some(render_backdrop));
            matched = 1;
            if matched == state.order.len() {
                continue;
            }
        }
        let Some(phase) = phases.get(&view.retained_view_entity) else {
            continue;
        };
        // Visit the native UI once. Keep the callback sequence in draw order,
        // moving each matched layer out of the remaining search range.
        for (index, item) in phase.items.values().enumerate() {
            let Some(key) = nodes.get(&item.entity.1.id()) else {
                continue;
            };
            let Some(offset) = state.order[matched..].iter().position(|id| id == key) else {
                continue;
            };
            state.order.swap(matched, matched + offset);
            segments.add(view.retained_view_entity, index, Some(render_backdrop));
            matched += 1;
            if matched == state.order.len() {
                break;
            }
        }
    }
}

fn needs_capture(
    key: LayerKey,
    config: &BackdropImages,
    images: &RenderAssets<GpuImage>,
    gpu_views: &mut BackdropViews,
) -> bool {
    // External images with zero blur are sampled directly by the material.
    if !config.live && config.blur_size.is_none() {
        return false;
    }
    if config.refresh == GlassBackdropRefresh::EveryFrame {
        return true;
    }
    let current_views = images
        .get(config.source.id())
        .zip(images.get(config.blurred.id()))
        .and_then(|(source, blurred)| {
            let downsampled = match &config.downsampled {
                Some(handle) => Some(images.get(handle.id())?.texture_view.id()),
                None => None,
            };
            let vertical = match &config.vertical {
                Some(handle) => Some(images.get(handle.id())?.texture_view.id()),
                None => None,
            };
            Some(BackdropViewIds {
                origin: config.origin,
                source: source.texture_view.id(),
                downsampled,
                vertical,
                blurred: blurred.texture_view.id(),
            })
        });
    if let Some(current_views) = current_views {
        if gpu_views.0.get(&key) != Some(&current_views) {
            config.cache.invalidate();
            gpu_views.0.insert(key, current_views);
        }
    } else {
        config.cache.invalidate();
    }

    config.cache.pending(config.revision)
}

fn render_backdrop(world: &World, ui_view: Entity, ctx: &mut RenderContext) {
    let target_entity = world.get::<UiViewTarget>(ui_view).unwrap().0;
    let backdrops = world.resource::<ExtractedBackdrops>();
    // Bevy invokes callbacks in the registered UI order, without a segment ID.
    let passes = &backdrops.cameras[&target_entity];
    let key = passes.order[passes.next.fetch_add(1, Ordering::Relaxed)];
    let backdrop = &backdrops.images[&key];
    let pipeline = world.resource::<BlurPipeline>();
    let prepared = world.resource::<PreparedBlurs>();
    let cache = world.resource::<PipelineCache>();
    let images = world.resource::<RenderAssets<GpuImage>>();
    let ready = if backdrop.blur_size.is_none() {
        images.get(backdrop.source.id()).is_some()
    } else {
        prepared.ready(key, pipeline, cache)
    };
    if !ready {
        return;
    }
    if backdrop.live {
        let target = world.get::<ViewTarget>(target_entity).unwrap();
        let image = images.get(backdrop.source.id()).unwrap();
        let source = target.main_texture();
        let diagnostics = ctx.diagnostic_recorder();
        let diagnostics = diagnostics.as_deref();
        let span = diagnostics.time_span(ctx.command_encoder(), "liquid_glass_capture");
        let mut src = source.as_image_copy();
        src.origin = Origin3d {
            x: backdrop.origin.x,
            y: backdrop.origin.y,
            z: 0,
        };
        ctx.command_encoder().copy_texture_to_texture(
            src,
            image.texture.as_image_copy(),
            image.texture.size(),
        );
        span.end(ctx.command_encoder());
    }
    prepared.render(key, pipeline, cache, images, ctx);
    backdrop.cache.complete(backdrop.revision);
}
