# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, proposal typography, choice rows, and Snooze affordance use semantic theme tokens. Decision rows grow with wrapped question text while keeping requester metadata on its own line. The detail reading column is capped at the chat width and remains left-aligned; each response choice is a full-width HullRow with hover, selected and keyboard-focus states, plus 1/2 shortcuts. Snooze and the primary Answer action stay visible in a sticky footer while detail content scrolls. Proposal evidence is explicitly labeled as prior choices behind the suggestion, stale option text is plain and struck through, and selected question rows avoid a redundant accent outline. App check, strict Clippy, and all App tests pass. This is one completed Inbox polish batch, not Slice 11 completion.

## Next

1. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
3. Later keymap follow-up from #621 designer review: detect hand-edited duplicate bindings (including duplicate Cmd-K) and show only one Open keymap file action in the malformed-file state.
