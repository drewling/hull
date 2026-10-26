# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, proposal typography, choice rows, and Snooze affordance use semantic theme tokens. Decision rows grow with wrapped question text while keeping requester metadata on its own line. The detail reading column is capped at the chat width and remains left-aligned; response choices use full-width focusable rows with a selected check, and Snooze is a visible ghost action with its keyboard hint. Detail and list rendering live in `decisions_view/detail.rs`: the parent production source is now 48,437 bytes, down from 65,679, with the extracted module at 26,270 bytes. The extraction leaves tests unchanged. App check, strict Clippy, and all App tests pass. This is one completed Inbox polish batch, not Slice 11 completion.

## Next

1. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
3. Later keymap follow-up from #621 designer review: detect hand-edited duplicate bindings (including duplicate Cmd-K) and show only one Open keymap file action in the malformed-file state.
