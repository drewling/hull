# Hull patch to gpui-component 1.1.0

The published `gpui-component` 1.1.0 crate from crates.io (GPUI Kit `v1.1.0`, built on standalone `gpui` 0.3.0) plus the changes below. The manifest is the published one with `gpui-base` pointed at `../gpui-base` and the `speech` feature split (below); `Cargo.lock`, `Cargo.toml.orig` and `README.md` are dropped.

Hull draws native glass behind a button. A glass layer added with `Button::child` lands inside the
clipped, padded `content` row, so it shrinks to the label, and it makes `children.is_empty()` false,
so icon-only buttons lose their fixed square size.

- `underlay: Option<AnyElement>` field and `Button::underlay(impl IntoElement)`.
- In `render`, the underlay is appended as a child of the root just before `content`, outside it and
  not counted in the icon-button check.
  It sits in an absolute full-size wrapper that drops to 20% opacity while the button is disabled, so
  the fill dims with the label. A button whose caller set a visible background draws no underlay:
  that fill says something, such as Stop or a selected toggle.
- When an underlay is set, the root joins the `button-underlay` group. An absolute `underlay-feedback`
  overlay (the top-left corner radius of the button's style, else its `rounded` setting) tints on
  group hover (hovered bg at 20% opacity) and group active (35%) while the button is interactive; a
  selected button's selected bg is drawn there instead, over the underlay.

Drop this patch when upstream offers an equivalent.

## Dialog surface overlay

`dialog::DialogSurfaceOverlay(fn(String, f32) -> AnyElement)`, a global the app may set. Dialog and
AlertDialog share one render, which adds the returned element as the last child of the surface with
the entrance progress (1 at the start, 0 once settled) so Hull can blur the surface while it enters.
Upstream now paints the backdrop inside the fading dialog layer, so the old backdrop opacity hunk is gone.
The patch is about 12 lines in `src/dialog/dialog.rs`. Drop it when upstream offers an equivalent.

## Input placeholder tone

`src/input/input.rs` passes `muted_foreground.opacity(0.7)` as the editor style's `muted_foreground`, which the editor uses for placeholder text only, to match FigCraft's lighter placeholder. Drop it when the editor style gains a placeholder color.

## Dialog motion

`theme::MotionTokens` gains `surface_enter` (320ms) and `surface_exit` (180ms). Dialogs and alerts enter on a critically damped spring of that perceptual duration (`FadeSlide`, now the default, with the medium travel) and leave on `easing_exit` over `surface_exit`. `Dialog::motion_transition` takes `closing`. `ANIMATION_DURATION` is the entrance's settling time. Numbers and sources are in `docs/design/motion.md`.

Under Reduce Motion, `root.rs` crossfades dialogs over `duration_fast` with no travel or blur when the app registers the `DialogCrossfade` global; otherwise they change instantly. `Dialog::on_close` is deferred by the exit duration (immediate when it is zero) so builders keep their content while the dialog leaves.

## Keyboard-only focus ring
- `focus_style` (the ring every control draws) and the `Input` focused border apply only when
  `window.last_input_was_keyboard()`. A control focused by a click, or by a dialog opening after one,
  shows nothing until the next key press, as Hull's own `focus_ring_on` already does.

A focused `Input` keeps a border colour the caller set, such as the invalid state, instead of the
ring colour (`src/input/input.rs`).

## Dialog close action width

`DialogClose` wraps its trigger in a `flex_none` div instead of `size_full`, so a lone Done or Cancel button keeps its size and sits at the footer's end edge.

## Menu radius

`styled::MENU_RADIUS` (14 px) rounds popup menus and selects; menu rows are 28 px with a 2 px gap and 4 px padding, their radius concentric with the surface (`src/menu/popup_menu.rs`, `src/select.rs`).

## Hyper key symbol

`Kbd::format` shows Shift, Control, Option and Command together as `✦` on macOS, so every shortcut hint Hull draws (`Kbd` tags, palette, tooltips) agrees. Other combinations are unchanged. Drop it when upstream offers an equivalent.

## Language resources

The highlighter registry lists built-in names immediately and loads each grammar and its queries on first use.
Input defaults are also cached on first use so opening Hull does not compile Python indentation rules (#7049).

## Microphone opens off the main thread

`speech::Microphone::start` opened the input device before returning, which froze the window while a
slow device (Bluetooth) woke. `src/speech/microphone.rs` now opens it on a thread that owns the
stream until the subscription drops; open failures arrive through the sink. A recognizer should
call `SpeechSink::ready` from its first `push_audio`, so the state stays `Connecting` until audio
flows. Drop this patch when upstream offers an equivalent.

## Capture without system recognition

The `speech` feature is split into `speech-capture` (the microphone, through cpal) and `speech-system` (the platform recognizer), so Hull records audio for its own recognizer without linking Apple's Speech framework (`Cargo.toml`, `src/speech/mod.rs`, `src/speech/system/macos.rs`). Drop it when upstream splits them.

## Closing a dialog, then acting

`WindowExt::close_dialog_then` closes the newest dialog and runs a callback after its exit (`src/window_ext.rs`, `src/root.rs`), where callers clear the state the dialog's builder reads.

## One icon size

`styled::ICON_SIZE` (14 px) is the box of every `Icon` without a pixel size and of the XSmall, Small and Medium presets (`src/icon.rs`). Upstream scales those by the rem, which Hull sets to 13 px, so buttons, menus and rows each drew a different size (#7716).

## Public managed tooltip

`tooltip::ManagedTooltipExt` is public so Hull's sidebar rows can open their tooltip to the side (`managed_tooltip_at`), as buttons already can. Drop it when upstream exports it.
