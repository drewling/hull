# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. The reusable `HullRow` now backs Inbox decision rows, and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. The token baseline and shared primitives are in place, not Slice 11 completion.

## Next

1. Implement sidebar designer-list items 1 to 7 with selected, hover, focus, and collapsed-rail states.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
