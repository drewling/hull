# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. The deterministic focus cycle and dark selected/hover contrast tests pass. This is the shared foundation, not Slice 11 completion.

## Next

1. Review the sidebar row states in the running light and dark app and finish any remaining designer-list follow-ups.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
