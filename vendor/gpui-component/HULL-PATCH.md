# Hull patch to gpui-component 0.12.0

Published `gpui-component` 0.12.0 plus `Button::underlay`, about 30 added lines, all in
`src/button/button.rs`. `Cargo.lock` and `.cargo-ok` are dropped.

Hull draws native glass behind a button. A glass layer added with `Button::child` lands inside the
clipped, padded `content` row, so it shrinks to the label, and it makes `children.is_empty()` false,
so icon-only buttons lose their fixed square size.

- `underlay: Option<AnyElement>` field and `Button::underlay(impl IntoElement)`.
- In `render`, the underlay is appended as a child of the root just before `content`, outside it and
  not counted in the icon-button check.
- When an underlay is set, the root joins the `button-underlay` group. If the button is interactive and
  not selected, an absolute `underlay-feedback` overlay (the top-left corner radius of the button's
  style, else its `rounded` setting) tints on group hover (hovered bg at 20% opacity) and group
  active (35%).

Drop this patch when upstream offers an equivalent.
