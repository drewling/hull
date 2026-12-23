# Hull patch to gpui-base 0.13.0

`gpui-base` 0.13.0 from GPUI Kit at `87be3e5d4378743fe1880587c22800a93be1d9f6` (the pinned git revision, built on standalone `gpui` 0.3.0) plus edit command availability. The manifest is the normalized one `cargo vendor` writes.

The native Edit menu validates each item with GPUI's `is_action_available`, which only asks whether a
listener for the action sits on the focus path. The input listened for Cut, Copy, Undo and Redo
whether or not it could act, so the menu offered Cut in an empty field and Undo with no history.
Each listener is now installed only while its command can act:

- `src/input/base/state.rs`: Cut and Copy while `is_copyable()` (a non-masked selection), Undo and
  Redo while `UndoManager::can_undo` / `can_redo`. With nothing selected, Copy falls through to `Root`.
- `src/input/base/undo_manager.rs`: `can_undo` and `can_redo`, counting changes pending in an open
  transaction the same way `undo` and `redo` do.
- `src/root.rs`: `Root`'s window-wide Copy listens only while `TextSelection::has_selection`.

Keystrokes redraw a dirty window before dispatch, so shortcuts see the same state as the menu.
Drop this patch when upstream offers an equivalent.

A resize handle's band blocks mouse input to what lies behind it except scrolling
(`src/resizable/resize_handle.rs`: `block_mouse_except_scroll` instead of `occlude`), so a divider
inside a scrolling region, such as Hull's tiled team chats, does not stop the region scrolling
when the pointer rests on it.

A `TextView` that does not scroll itself lays out every top-level block but skips prepaint and paint
of the blocks clipped out of view (`src/text/document.rs`), so a very long reply costs less per
frame. While a selection involves the view, the blocks holding its two ends are drawn too and
report what is selected in them; the blocks between are copied whole. Such a view resolves a
selection endpoint to its block from the block bounds of the last layout (`src/text/state.rs`,
`src/text/selection_adapter.rs`). Every block is drawn while a reveal is pending, since a reveal
needs its line laid out.

A revealed line (`src/text/inline.rs`) asks the enclosing list for two lines of room on both sides,
so it does not come to rest under an edge fade.
