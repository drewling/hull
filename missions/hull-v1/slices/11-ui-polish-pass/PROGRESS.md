# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. Shortcuts Up/Down now uses shared clamped list stepping while filter text remains editable and navigation keeps its own focus transition. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, proposal typography, choice rows, and Snooze affordance use semantic theme tokens. Decision rows grow with wrapped question text while keeping requester metadata on its own line. The detail reading column is capped at the chat width and remains left-aligned; each response choice is a full-width HullRow with hover, selected and keyboard-focus states, plus 1/2 shortcuts. Snooze and the primary Answer action stay visible in a sticky footer while detail content scrolls. Proposal evidence is explicitly labeled as prior choices behind the suggestion, stale option text is plain and struck through, and selected question rows avoid a redundant accent outline. App check, strict Clippy, and all App tests pass. This is one completed Inbox polish batch, not Slice 11 completion.

Inbox Undo follow-up #836: the 1440x900 mounted regression reproduces the former wide-entry Tab failure without forcing `detail_open=true`. The correction follows visible detail and retains the compact guard. Native light/dark verification passed at app-code head `b555e9c5` on October 29 at 12:03Z: H changes count 7 to 6, three Tabs visibly focus Undo, focus retains the toast through a 4.5-second wait, and Enter restores the original question/count 7 without answer validation. [Window-only sequence evidence and exact binary hash](https://github.com/tayoonabule/hull/pull/836#issuecomment-6496169625). Scratch Store handles and teardown were verified. Earlier `dc419fdf` native failures are historical evidence. Zero-row behavior is mounted-tested, not separately native-tested; this does not complete Slice 11.

The learned screen's evidence list has a padded, accessible “Show all” control and a keyboard-accessible “Show fewer” action that restores the three-item preview. Switching beliefs resets expansion. The list focus handler leaves nested evidence actions in native Tab order. The selected Priorities card now uses the shared hover tint so the keyboard focus ring remains the strongest signal, and Show all/Show fewer use the full-strength shared focus token at 2px. Strict App Clippy and all 364 App tests pass, with one test ignored, on this follow-up. The exact app-code release build succeeded on `d96a8ee2`; manual window captures from that app code show the selected tint in light and dark, and the focused Show all control in dark. The light expanded frame shows the Show all control without a focus ring, so light Show all focus is unverified. Before input, the app PID argv, scratch HOME/data directory and Store handles were verified; teardown was confirmed after capture. The focus/tint nits from #846 are closed. Optional Show all chevron and narrow-window evidence remain open; this does not complete Slice 11.

Inbox Refresh now sits in the header's right slot as a ghost icon with a tooltip and accessible label, retaining its reload callback. At source head `261b0aed`, scratch-only native light/dark captures show Tab reaching the first answer choice and then the answer editor. The existing routing test covers row, choices and editor mapping; its synthetic header focus test does not prove rendered header traversal. Reverse wrap and keyboard activation of Refresh remain unverified. Focused routing test, strict App Clippy and the 365-test App suite passed before capture; the exact capture-head release build passed. No real-model path was exercised. This is bounded evidence, not full Inbox keyboard acceptance.

## Next

Loader 2 replaces the composer start spinner and renders truthful transcript Working/tool activity from the Runtime contract. At `34dc3074`, strict App Clippy and full tests passed in default (376 passed, one ignored) and offscreen-capture (377 passed, one ignored) builds. Designer and reviewer accepted simulated production-consumer light/dark, narrow, reduced-motion and finish geometry evidence in PR #864 comment 6496526452. Static contrast is above 3:1 in both themes and synthetic Finished preserves transcript position. These frames do not prove actual terminal projection/history refresh, composer-start visuals, native motion smoothness, or provider/tool execution. The isolated real `hi` attempt failed at the provider HTTP-response boundary. Normal integration of newer main retains Inbox editor Tab bindings in centralized startup setup; integration checks remain pending. PR #864 stays draft, with standalone demo and earlier rejected captures stale.

<<<<<<< HEAD
1. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.

## Polish ranking vs ChatGPT, Claude Code and the references (provisional)

Provisional until core-qa's one-head capture set arrives (requested 03:16Z). Ranked by first-use impact from existing light captures (dark viewed for project home only) and the shipped source, not yet side by side with the reference apps. Each gap gets re-checked against the closest reference once the frames land. Owners are suggestions, main-lead assigns.

| Rank | Screen | Closest reference | Gap a user of that app notices first | Owner | Was item |
|---|---|---|---|---|---|
| 1 | Hull chat | ChatGPT, Claude Code | Composer and transcript feel less settled: notices, mic and send states, empty and draft frames not yet graded | ui-impl-2 | composer notice removal, #843 |
| 2 | Project home | Linear project overview | Ragged seat chips and repeated "Scope unavailable" make the page look unfinished. Target: [project-home.md](../../../../docs/design/screens/project-home.md) | ui-impl | 3, 4, 5 |
| 3 | Sidebar | Linear, Zed | Settings is a text glyph, clipped provider chips in the footer, Add project row. Target: sidebar.md | ui-impl | Settings glyph, chips |
| 4 | First run | Zed onboarding, Conductor | No guided first step, add a project first. Target: onboarding.md | ui-impl | onboarding |
| 5 | Inbox | Linear Inbox | J/K hint reads as a tab, Refresh and states uneven. Target: inbox.md | ui-impl-2 | Inbox hint |
| 6 | Learned | Apple Settings detail | Typed breadcrumb chevron, disabled Update now with no reason, Keymap link. Target: learned.md | core-impl-3 | breadcrumb, Update now, Keymap |
| 7 | Routines | Codex automations | Empty state is blank. Target: routines.md | core-impl-2 | Routines empty |
| 8 | Project menu | Linear, Zed menus | Inline button row instead of a popover. Target: sidebar.md | ui-impl | project menu |
| 9 | Dark mode | all | No dark coverage on most screens, Hull icon dark | core-qa | dark, Hull icon |
| 10 | Seat view, New Work, Settings, palette | Zed, Zeron | Not yet compared, waiting for captures | designer | none |
=======
1. Designer: side-by-side comparison of every screen against its closest reference (ChatGPT, Claude Code, Zeron, Zed and the rest of the reference folder), with the biggest gaps ranked and owned. The 2026-10-30 defect list (14 items, routed by queue) is the starting point.
2. Owners fix the top gaps per screen, with light and dark captures. The last raw radius (`hull_conversation.rs:267`) rides along in an existing PR.
3. Refresh the README screenshots, then run the click-through and review.
>>>>>>> origin/main

## Interaction states audit, sidebar and seat view (source read at origin/main, not run)

`HullRow` gives hover, selected and pressed (`Theme::list_row`), and focus ring plus tab stop only when `.focusable()` or `.track_focus()` is set. `Button` brings its own states. Gaps:

| Where | Missing | Fix |
|---|---|---|
| `widgets.rs` sidebar-settings (wide row) | focus ring and tab stop, tooltip (rail version has both) | `.focusable()`, tooltip |
| `widgets.rs` sidebar-inbox | focus ring and tab stop, no tooltip | `.focusable()` |
| `sidebar_rendering.rs` project-routines, project-user-model | focus ring and tab stop | `.focusable()` |
| `sidebar_rendering.rs` project row (Button) | Button hover is kit ghost, not full-row `list_row` fill, so it differs from seat rows | route through `HullRow` or match fill |
| `sidebar_rendering.rs` new-project (+) | hidden until header hover, shown on focus, ok. Tooltip "Add project" missing | `.tooltip` |
| `sidebar_rendering.rs` needs-you title Buttons, mission and slice Buttons | ghost Button hover, not `list_row`, no tooltip for truncated titles | HullRow plus tooltip with full title |
| `sidebar_rendering.rs` inline Rename, Move up, Move down, Archive | small ghost buttons, no tooltips, replaced by popover per sidebar.md | see sidebar.md |
| `seat_view/presentation.rs` seat-control-action (Hand back, Take control) | no tooltip saying what control means | tooltip |
| `seat_view/context_inspector.rs` Copy, Close, Retry | no tooltip, fine as labelled buttons, but Copy gives no "Copied" feedback | transient "Copied" label |
| `transcript/toolbar.rs` Follow latest, Load next page, Retry | labelled, ok | none |
| `seat_todo_view.rs` plan expand toggle | `.secondary()` full-width, not a list row, no chevron hover state checked | align to row |
| `composer_pill.rs` chips (model, effort etc.) | `tab_stop(false)` with wrapper focus, ok, hover only the kit ghost, text_muted at rest | check hover frame |

Already good: seat rows (tooltip, keyboard ring), rail rows (focusable, tooltips), project actions button (tooltip, group hover), composer send and routine buttons (tooltips).
