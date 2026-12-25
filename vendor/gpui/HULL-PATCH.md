# Hull patch to gpui 0.3.0

Published `gpui` 0.3.0 (Zed's standalone GPUI, tag `v0.3.0`, `531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`) plus a glass cutout: a quad that clears the scene
inside a rounded rectangle so a native NSView (control glass) beneath the window shows through.
Pairs with the patch in `../gpui_platform_apple`. The `Cargo.lock`,
`.cargo-ok` and `.cargo_vcs_info.json` files are dropped.

- `src/scene.rs`: `BorderStyle::Clear = 2` (not a border; marks the cutout quad).
- `src/scene.rs`: `Scene::try_insert_primitive` gives a `Clear` quad `max_shared_kind = NativeView`.
  It then shares the draw order of the topmost primitive it overlaps, and the renderer's sort by
  kind draws it before that primitive's text and icons, so a cutout painted after a button label
  cannot cover it.
- `src/window.rs`: `Window::paint_glass_cutout(bounds, radius)` (macOS only) inserts the `Clear` quad.
- `src/window.rs`: `Window::element_opacity` is public. A cutout ignores opacity, so control glass
  behind a button checks it and leaves the button's own fill while disabled or fading.

- `src/arena.rs` starts element and event arenas at up to 256 KiB. Normal overflow chunks use
  the same bound. An allocation larger than that still gets the configured chunk size, and a
  smaller frame releases chunks it no longer needs (#7049).

- `src/window.rs`: `Window::paint_sampled_svg` moves an SVG sprite by a caller's function of time
  before each present, and `src/scene.rs`'s `SpriteAnimation` holds that function beside the timed
  transformation. It animates the Hull loader without re-rendering views (#7661).

- `src/window.rs`: `Window::set_zoom` and `Window::zoom` are page zoom. Layout gets `1 / zoom` of
  the window, pointer positions are translated, and text and vectors are rasterized at the larger
  size.
- `src/assets.rs`: `RenderImage::with_scale_factor` lays an image out at its pixel size divided by
  the factor (chat thumbnails).
- `src/app.rs`, `src/arena.rs`: the event arena starts at 16 KiB (`Arena::with_initial_capacity`).

Drop these patches when upstream gains equivalents.
