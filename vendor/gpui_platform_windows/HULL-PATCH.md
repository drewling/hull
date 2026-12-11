# Hull patch to gpui_platform_windows 0.3.0

Source: published `gpui_platform_windows` 0.3.0 from crates.io. Hull patches the GPUI 0.3.0 trait to pass the native hit-test point into the window-control callback. The published Windows platform adapter still used the callback without a point.

- `src/window.rs` stores and accepts `FnMut(Point<Pixels>) -> Option<WindowControlArea>`.
- `src/events.rs` converts the `WM_NCHITTEST` screen point to client coordinates and logical pixels before calling the callback.

Drop this patch when the published platform crate accepts the hit-test point directly.
