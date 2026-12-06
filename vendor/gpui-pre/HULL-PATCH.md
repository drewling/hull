# Hull patch to gpui-pre 0.3.15

Published `gpui-pre` 0.3.15 plus one change, a glass cutout: a quad that clears the scene
inside a rounded rectangle so a native NSView (control glass) beneath the window shows through.
Pairs with the patch in `../gpui-pre-apple`. Everything else is unmodified, and the `Cargo.lock`
and `.cargo-ok` files are dropped.

- `src/scene.rs`: `BorderStyle::Clear = 2` (not a border; marks the cutout quad).
- `src/scene.rs`: `Scene::try_insert_primitive` gives a `Clear` quad `max_shared_kind = NativeView`.
  It then shares the draw order of the topmost primitive it overlaps, and the renderer's sort by
  kind draws it before that primitive's text and icons, so a cutout painted after a button label
  cannot cover it.
- `src/window.rs`: `Window::paint_glass_cutout(bounds, radius)` (macOS only) inserts the `Clear` quad.

Drop this patch when upstream gains an equivalent.
