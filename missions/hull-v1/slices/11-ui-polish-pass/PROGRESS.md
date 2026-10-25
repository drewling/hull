# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces now use the shared radius tokens. This is the token baseline only, not Slice 11 completion.

## Next

1. Build the reusable `HullRow` and focus-trap helper.
2. Implement sidebar designer-list items 1 to 7 with selected, hover, focus, and collapsed-rail states.
3. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
