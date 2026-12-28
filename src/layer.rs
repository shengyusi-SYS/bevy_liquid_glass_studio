//! A single cropped image per camera and opt-in layer, shared across surfaces.
use std::collections::HashMap;

use bevy::prelude::*;

use crate::{
    GlassGroup, GlassLayer, GlassNode, GlassStatistics, group::GroupLayout, ui::BackdropImages,
};

pub(crate) type LayerKey = (Entity, GlassLayer);

#[derive(Resource, Default)]
pub(crate) struct LayerBackdrops(HashMap<LayerKey, BackdropImages>);

impl LayerBackdrops {
    pub fn get(&self, camera: Entity, layer: Option<&GlassLayer>) -> Option<&BackdropImages> {
        self.0.get(&(camera, *layer?))
    }
}

/// The UI transform already includes DPI and UI scale. Cover both projected
/// axes, including a rotated or stretched node, in physical camera pixels.
fn bounds(
    node: &ComputedNode,
    transform: &UiGlobalTransform,
    visible: &InheritedVisibility,
    clip: Option<&CalculatedClip>,
) -> Option<Rect> {
    if node.is_empty() || !visible.get() || clip.is_some_and(CalculatedClip::is_fully_clipped) {
        return None;
    }
    let size = transform.matrix2.x_axis.abs() * node.size().x
        + transform.matrix2.y_axis.abs() * node.size().y;
    Some(Rect::from_center_size(transform.translation, size))
}

// Give moving surfaces space to grow. Holding the crop until the required
// pixels leave it also avoids rebinding a material for every pixel of travel.
fn crop(bounds: Rect, target: UVec2, previous: Option<URect>) -> URect {
    const BLOCK: u32 = 64;
    let min = bounds.min.as_uvec2();
    let max = bounds.max.ceil().as_uvec2().min(target);
    let required = max - min;
    let mut size = ((required + UVec2::splat(BLOCK - 1)) / BLOCK * BLOCK).min(target);
    if let Some(old) = previous
        && old.size().cmple(target).all()
        && old.size().cmple(size + UVec2::splat(BLOCK)).all()
    {
        if old.max.cmple(target).all() && old.min.cmple(min).all() && old.max.cmpge(max).all() {
            return old;
        }
        // A short stretch should not shrink/grow the texture on every slide.
        size = size.max(old.size());
    }
    let origin = min.saturating_sub((size - required) / 2).min(target - size);
    URect::from_corners(origin, origin + size)
}

pub(crate) fn prepare(
    mut layers: ResMut<LayerBackdrops>,
    mut images: ResMut<Assets<Image>>,
    mut stats: ResMut<GlassStatistics>,
    cameras: Query<(&Camera, &BackdropImages)>,
    surfaces: Query<(
        Entity,
        &GlassLayer,
        &ComputedUiTargetCamera,
        &ComputedNode,
        Option<&GlassNode>,
        Option<(&GlassGroup, &GroupLayout)>,
    )>,
    geometry: Query<(
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        Option<&CalculatedClip>,
    )>,
    mut regions: Local<HashMap<LayerKey, Rect>>,
) {
    stats.layer_pixels = 0;
    if surfaces.is_empty() && layers.0.is_empty() {
        return;
    }
    regions.clear();
    let rect = |entity| {
        let (node, transform, visible, clip) = geometry.get(entity).ok()?;
        bounds(node, transform, visible, clip)
    };
    for (entity, &layer, camera, node, glass, group) in &surfaces {
        if layer == GlassLayer::default() {
            continue;
        }
        let Some(camera) = camera.get() else { continue };
        let Ok((view, base)) = cameras.get(camera) else {
            continue;
        };
        if !view.is_active {
            continue;
        };
        let (surface, style, blend) = if let Some(glass) = glass {
            (rect(entity), &glass.style, 0.)
        } else if let Some((group, layout)) = group {
            (
                layout
                    .members
                    .iter()
                    .copied()
                    .filter_map(rect)
                    .reduce(|a, b| a.union(b)),
                &group.style,
                group.blend_radius.max(0.),
            )
        } else {
            continue;
        };
        let Some(mut area) = surface else { continue };
        let (origin, size, ..) = base.viewport.unwrap_or((UVec2::ZERO, base.size, 0., 1.));
        let viewport = Rect {
            min: Vec2::ZERO,
            max: size.as_vec2(),
        };
        area = area.intersect(viewport);
        if area.is_empty() {
            continue;
        }
        let pad = (blend + style.max_refraction_offset()) / node.inverse_scale_factor() + 2.0;
        area.min += origin.as_vec2() - Vec2::splat(pad);
        area.max += origin.as_vec2() + Vec2::splat(pad);
        regions
            .entry((camera, layer))
            .and_modify(|r| *r = r.union(area))
            .or_insert(area);
    }
    if layers.0.len() != regions.len() || layers.0.keys().any(|key| !regions.contains_key(key)) {
        layers.0.retain(|key, _| regions.contains_key(key));
    }
    for (&key, &area) in regions.iter() {
        let (_, base) = cameras.get(key.0).unwrap();
        let previous = layers.0.get(&key);
        let previous_rect = previous.map(|b| URect::from_corners(b.origin, b.origin + b.size));
        let region = crop(area, base.size, previous_rect);
        stats.layer_pixels += u64::from(region.width()) * u64::from(region.height());
        if let Some(old) = previous
            && old.size == region.size()
            && old.format == base.format
        {
            stats.backdrop_updates += old.cache.updates();
            if old.origin != region.min || old.revision != base.revision {
                let layer = layers.0.get_mut(&key).unwrap();
                layer.origin = region.min;
                layer.revision = base.revision;
                layer.refresh = base.refresh;
            }
            continue;
        }
        layers.0.insert(key, base.local(&mut images, region));
        stats.layer_allocations += 1;
    }
}
