# Bevy Liquid Glass

[English](README.md) · 简体中文

适用于 Bevy UI 的液态玻璃库，支持共享实时背景、折射、模糊和形状融合。

![液态玻璃交互预览](docs/images/preview.png)

## 运行示例

需要 Rust 1.97.1 或更高版本。在仓库根目录运行示例。

```sh
cargo run --locked --example ui_panel
cargo run --locked --example minimal
```

`ui_panel` 支持导入背景、实时调参和复制 Rust 配置。
在 WSLg 上，`./examples/preview.sh --locked` 通过 OpenGL 和 X11 使用 D3D12。

## 接入应用

使用锁定版本的 [Bevy 0.20.1 fork](https://github.com/shengyusi-SYS/bevy/tree/b4b5717b05ee3c8580826ce2514cf47642a8e422)。
该 fork 提供 `UiPassSegments`，供库在两段 UI 绘制之间捕获背景。

```toml
[dependencies]
bevy = { version = "=0.20.1", default-features = false, features = ["bevy_winit", "default_font", "x11", "wayland"] }
bevy_liquid_glass = { git = "https://github.com/shengyusi-SYS/bevy_liquid_glass_studio.git", branch = "main" }

[target.'cfg(target_os = "linux")'.dependencies]
winit = { version = "0.30", default-features = false, features = ["wayland-dlopen"] }
```

将 [Cargo.toml](Cargo.toml) 中的完整 `[patch.crates-io]` 配置复制到工作区根 manifest，
让应用与库使用同一份 Bevy 源码。Linux 下的 `winit` 配置会在运行时加载系统 Wayland 库。

1. 在 Bevy 的 `DefaultPlugins` 之后添加 `LiquidGlassPlugin`。
2. 给 UI 相机添加 `GlassBackdrop`。
3. 给 UI 节点添加 `GlassNode`。要融合形状，将 `GlassMember` 节点放在 `GlassGroup` 下。

完整的可运行配置见仓库内的[最小示例](examples/minimal.rs)。

## 渲染行为

- 默认情况下，同一相机上的玻璃共享首个基础玻璃表面之前已绘制的场景和 UI。
  也可以通过 `GlassBackdrop.source` 指定一张与渲染目标等大的图像。
- 要让透镜折射玻璃面板，先绘制面板，再绘制带 `GlassLayer(1)` 的 `GlassNode`。
  在透镜之前绘制的文字会参与折射，之后绘制的文字保持原样。
  对于细笔画，可启用 `GlassStyle.smooth_refraction` 让轮廓内外的图像平滑衔接。
  同一相机上编号相同的节点和玻璃组共用一次局部复制。采样时机由绘制顺序决定，只有基础层执行模糊。
- 背景默认逐帧刷新。静态背景可使用 `GlassBackdropRefresh::OnDemand`，更改场景或 UI，
  或通过 GPU 写入源图像后，将 `GlassBackdrop` 标记为已更改。
- 库面向原生 SDR UI。玻璃组支持平移和轴对齐缩放，并继承组容器或其祖先的裁剪。

模糊分辨率、分组限制和坐标单位见[架构说明](docs/architecture.md)。

## 调试预览

在 Ubuntu 或 Debian 上，开启 `ui-debug` 需要 `pkg-config` 和 `libasound2-dev`。
运行 `cargo run --locked --example ui_panel --features ui-debug`，
可在 `127.0.0.1:15704` 启用本地 BRP 调试接口。WSLg 下可给启动脚本传入 `--features ui-debug`。
检查状态和截图等命令见 `python3 examples/ui_debug.py --help`。

## 许可证

库的原创代码采用 MIT 许可证。光学效果改编自
[Liquid Glass Studio](https://github.com/iyinchao/liquid-glass-studio)（MIT），
UI 捕获改编自 [Beverly](https://github.com/AllTheCodeThatVictorWroteInBali/beverly)（Apache-2.0）。
详见 [LICENSE](LICENSE)、[NOTICE](NOTICE) 和 [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES)。
