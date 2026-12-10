# Hull patch to gpui 0.3.0

Published `gpui` 0.3.0 (Zed's standalone GPUI, tag `v0.3.0`, `531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`) plus one change, a glass cutout: a quad that clears the scene
inside a rounded rectangle so a native NSView (control glass) beneath the window shows through.
Pairs with the patch in `../gpui_platform_apple`. Everything else is unmodified, and the `Cargo.lock`,
`.cargo-ok` and `.cargo_vcs_info.json` files are dropped.

- `src/scene.rs`: `BorderStyle::Clear = 2` (not a border; marks the cutout quad).
- `src/scene.rs`: `Scene::try_insert_primitive` gives a `Clear` quad `max_shared_kind = NativeView`.
  It then shares the draw order of the topmost primitive it overlaps, and the renderer's sort by
  kind draws it before that primitive's text and icons, so a cutout painted after a button label
  cannot cover it.
- `src/window.rs`: `Window::paint_glass_cutout(bounds, radius)` (macOS only) inserts the `Clear` quad.

Drop this patch when upstream gains an equivalent.
