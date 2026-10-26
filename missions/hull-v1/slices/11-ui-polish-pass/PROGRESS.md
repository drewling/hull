# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, and proposal typography now use semantic theme tokens. The list and control dimensions retain their existing measurements; proposal text snaps to the shared label and meta scales.

## Next

1. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
3. Later keymap follow-up from #621 designer review: detect hand-edited duplicate bindings (including duplicate Cmd-K), owned by ui-impl-2. The single Open keymap file action in the malformed-file state landed in #657.
