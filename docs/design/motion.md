# Motion

One token set drives every animation. Tokens live in `theme/motion.rs` of the patched `gpui-component` ([drewling/gpui-kit](https://github.com/drewling/gpui-kit/blob/hull/v1.1.0/crates/component/src/theme/motion.rs); `MotionTokens`, read with `cx.theme().motion_tokens()`) and `crates/app/src/interaction_motion.rs` (panel spring, loader). New animation uses a token; add a token only for a second real caller.

## Principles (sources below)

- Springs are the default for movement: continuous position and velocity, and a retarget keeps velocity, so interrupted motion turns around instead of snapping. Linear is for spinners only. [1]
- Default to bounce 0 (critically damped). Small bounce is about 0.15; above about 0.4 is too exaggerated for UI. Hull uses none. [1]
- The duration of a spring is perceptual (its period), not its settling time. Never wait on settling to act; the tail is long. [1]
- Dialog exits are shorter than entrances so the UI under them is usable sooner. This is a design choice: Apple's own app open and close springs are 0.24s and 0.336s [4]. Menus and dropdowns are near instant, 150ms or less. [4]
- Reduce Motion replaces movement with a fade; never keep the travel or the blur. Dialogs crossfade over `duration_fast` (`DialogCrossfade`, registered in `main.rs`; tests that do not register it get an instant change). [3]
- Dialog `on_close` runs after the exit finishes, so builders that read state `on_close` clears keep their content while the dialog leaves. Escape, Cancel and the backdrop still end the dialog at once, and a dialog opened during the exit (the same one reopened) drops the stale `on_close`.
- GPUI has no element scale transform (images and SVGs only), so surfaces fade and travel a few points rather than scaling from 0.97 as AppKit and SwiftUI sheets do. The one exception is the sidebar Briefing row, which scales its visible content from 0.97 to 1 with its entrance (`NavItem::content_scale`); its hit target stays full size. Reduce Motion keeps it at 1.

## Desktop demonstrations

The overlay draws the Hull pointer ([references/cursor.svg](references/cursor.svg), from the Cursor page of the logo design) with a label naming the acting seat, "Hull" in Hull chat. The tip stays on the target and is the pivot. The label is white with a pale border, stays upright and shortens a long name.

The body hangs from the tip as a damped pendulum (3Hz, damping 0.35): a move drags it behind, at most 0.6rad, and it swings past once the tip stops. A new move starts from the current swing. Settling plays after the action is sent and never delays it. A click presses the pointer to 0.75 from the tip for 180ms. There is no click circle.

A first action places the pointer immediately. System Reduce Motion or an explicit reduced theme keeps it still at the drawn angle; a click fills the body with the outline colour and fades back over 350ms. Ending a session removes its overlay.

## Tokens

| Token | Value | Use |
| --- | --- | --- |
| `surface_enter` | critically damped spring, 320ms perceptual (about 99% at 320ms) | dialog and alert entrance, fade plus 8pt travel, blur settle follows the same progress |
| `surface_exit` + `easing_exit` | 180ms, cubic-bezier(0.4, 0, 1, 1) | dialog and alert exit |
| `spring_control` | critically damped, 180ms | checkbox, disclosure chevron and reveal, composer glow and focus ring |
| `spring_move` | 280ms, damping 0.85 | toggle thumb, tab indicator, slider |
| `SMOOTH` (panel spring) | critically damped, 350ms | sidebar collapse, panels, programmatic scroll |
| `duration_fast` / `easing_exit` | 120ms | toast exit |
| `duration_normal` / `easing_enter` | 180ms, cubic-bezier(0.16, 1, 0.3, 1) | toast enter |
| `spring_control` on the turn navigator | critically damped, 180ms | hovered position and presence for the transcript turn rail: marks ease to their widths, the preview glides between turns and a sweep retargets to the turn under the pointer; the preview text fades in over `duration_fast`; Reduce Motion updates at once (`turn_navigator_*` tests in `transcript/scroll_tests.rs`, frame `Turn navigator · motion`) |
| dropdown enter | 150ms ease-out cubic, 8pt slide, fade; no exit by design, macOS menus dismiss near-instantly | select, combobox, date picker |
| loader (`LoaderMode`) | Thinking 2.6s (`LOADER_ROCK`), Working 1.6s (`LOADER_HOP`), Compacting 1.5s (`LOADER_PRESS`), looping | the Hull symbol, and how it moves says what Hull is doing. **Thinking:** the bowl rocks and lingers on each side while reasoning arrives. **Working:** tools and loading; the bowl somersaults off its block, lands with a squash and settles, turning the other way each hop. **Compacting:** the bowl presses the block flat and springs back. Every cycle starts and ends on the resting symbol, which stands on the text baseline at about cap height and is the still shown for Reduce Motion (60% ink) and increased contrast. The symbol is drawn at 1.05 times its 16pt box, about its centre; the box, the line and the motion distances do not change, and no frame of a hop or rock is clipped. Nothing moves while Hull waits on the user |
| activity shimmer (`label_shimmer`) | `LABEL_SWEEP`, 2s linear, looping | the label of the activity row running now, beside the loader: a stretch's row while closed, else the running call or the Thinking that is arriving. A 48pt soft band of the chat background at 60% crosses the label and dims the letters it passes, in both themes. Finished, failed, stopped and waiting rows stay still, as does everything under Reduce Motion or Increase contrast. Like the loader it is one sprite the window moves at up to 60 frames a second without rendering any view (`paint_sampled_svg`), and a row scrolled out of sight has none. `ShimmerText` is not used: its `with_animation` renders the whole chat on every display refresh. The band is only unseen on the chat background, so a row drawn on any other surface needs that surface's colour |
| `enter_progress` (`spring_control`) | 0 to 1 and back, settles exactly | `DisclosureReveal` for Thinking, tool details, grouped tool calls and provider model lists. A reveal animates only for a reader's open or close action. A previously open row that remounts after scrolling or returning to chat draws at its settled full height with its open chevron. Closed controls unmount after their close animation so they leave keyboard navigation. The welcome "Try asking" label and cards fade in as the composer returns or projects load and out while a draft exists. |
| `panel_progress` (`SMOOTH`) on the file viewer | critically damped, 350ms | the split keeps drawing the outgoing file, covered so it cannot be clicked, while it shrinks; leaving a conversation closes its file viewer and Work Plan (see [Saved work plan](previews/plan-open-light.png) and [File viewer](previews/file-viewer-git-light.png)). Returning shows the chat. The nested file tree slides in from its left edge with the same progress |
| `panel_progress` (`SMOOTH`) on the sidebar seat icons | follows the sidebar's progress | one icon per seat travels from its rail slot to its list slot, status dot included, between the slots each layout measured as it painted (pod headings and independent scroll positions respected); a layout draws only an empty slot while its icon travels |
| `panel_progress` (`SMOOTH`) on the team grid | critically damped, 350ms | one progress, both directions. The selected tile glides between the full chat area and its cell (left, width, top and height blend; text stays at reading size and reflows to the animated width; it paints over the others and its ring fades with the progress). The other tiles fade in nearest column first with a small stable spread per seat, all inside the one progress so a large team is no slower; leaving runs the same progress backwards, so they fade out in reverse order around the selected seat, whichever seat is selected at that moment. The first draw holds the progress at 0 and the next frame targets 1 (the keyed transition adopts its first target, so without this the entrance snapped). The selected tile's header folds away with the progress because the single chat has none. A second toggle mid-flight retargets the same keyed progress and reverses from the current frame. The grid stays mounted until the exit settles at 0 (`TilesLeft`), then the shell shows the single chat. It settles at 0 or 1, so scrolling or streaming never replays it; Reduce Motion shows the final state at once (toggle, shortcut and palette share `toggle_team_chats`) |
| `duration_slow`, `easing_move` on the Hull composer | ease-out, once | the composer glides between its welcome and docked positions only when the first send leaves the welcome or Clear returns to it. A finished glide is retired, and leaving the chat drops a running one, so returning to a chat (another seat, Inbox, a relaunch with history) shows the composer docked in the first frame; Reduce Motion docks it at once |
| column width (⌘-scroll, ⌥⇧←/→) | exponential ease, a quarter of the remaining gap per frame, under 0.5pt snaps | the target is still a whole number of columns; the drawn width eases to it while the column under the pointer (the grid's left edge for keys) stays still; repeated steps retarget the same target; Reduce Motion jumps |

SwiftUI presets for reference [1][2]: `.smooth` duration 0.5 bounce 0, `.snappy` 0.5 bounce 0.15, `.bouncy` 0.5 bounce 0.3. Conversion: stiffness = (2π/duration)², damping = 2·sqrt(stiffness) at bounce 0. Hull's `Spring::new(duration)` and `SpringConfig::new(k, 2·sqrt(k), 1)` are that spring.

## Verification

`dialogs::tests::dialog_enters_smoothly_and_leaves_faster` steps the test clock at 16ms: the surface never overshoots and the exit takes about 180ms. `reduced_motion_dialogs_crossfade` covers Reduce Motion.

## Dialog entrance blur

The entrance blur follows the dialog's own progress over the bounded dialog surface. The supported AppKit alternatives do not preserve that interaction: `NSVisualEffectView` selects a system material and a within-window or behind-window blend, without a controllable blur radius, while `NSGlassEffectView` supplies dynamic glass rather than a transition blur. GPUI's supported blurred-window setting also applies to the whole window. Keep the existing native backdrop layer unless GPUI or AppKit adds a bounded, variable-radius in-window blur. The implementation is in `composer_pill/control_glass.m`; it is non-interactive and remains hidden when the required layer API is unavailable.

## Sources

1. Apple, WWDC23 "Animate with springs" (10158): perceptual duration and bounce, bounce 0 default, settling duration, velocity preservation on retarget.
2. Apple, WWDC23 "Explore SwiftUI animation" (10156) and "Wind your way through advanced animations" (10157): presets and custom springs.
3. Apple HIG, Motion and Accessibility: make motion optional, honor Reduce Motion (`accessibilityDisplayShouldReduceMotion`). The HIG pages are script-rendered and could not be fetched here; this is from memory and unverified.
4. AppKit `NSAnimationContext` default duration 0.25s (from memory, not re-fetched). Menu timing is a convention, not a measured Apple number. App open and close springs are from third-party recordings (Salaja, "The Apple Doesn't Fall Far From the Tree", Nov 2026), not primary.
5. Apple, [NSVisualEffectView](https://developer.apple.com/documentation/appkit/nsvisualeffectview) and [NSVisualEffectView.BlendingMode](https://developer.apple.com/documentation/appkit/nsvisualeffectview/blendingmode): material and within-window or behind-window blending.
6. Apple, [NSGlassEffectView](https://developer.apple.com/documentation/appkit/nsglasseffectview): dynamic glass with style, tint and corner radius.

Switching seats immediately shows the selected seat’s chat ([conversation](previews/transcript-bottom-edge-light.png), [tiled chats](previews/seat-tiled-light.png)); a file preview belongs to its original seat and is not carried across. The same applies with Reduce Motion.
