# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, proposal typography, choice rows, and Snooze affordance use semantic theme tokens. Decision rows grow with wrapped question text while keeping requester metadata on its own line. The detail reading column is capped at the chat width and remains left-aligned; each response choice is a full-width HullRow with hover, selected and keyboard-focus states, plus 1/2 shortcuts. Snooze and the primary Answer action stay visible in a sticky footer while detail content scrolls. Proposal evidence is explicitly labeled as prior choices behind the suggestion, stale option text is plain and struck through, and selected question rows avoid a redundant accent outline. App check, strict Clippy, and all App tests pass. This is one completed Inbox polish batch, not Slice 11 completion.

The learned screen's evidence list now has a padded, accessible “Show all” control and a keyboard-accessible “Show fewer” action that restores the three-item preview. Switching beliefs resets expansion. The list focus handler leaves nested evidence actions in native Tab order. Focused behavior coverage, strict App Clippy, and all 350 App tests pass on `fa249f24`. Exact-head light/dark keyboard captures and visual spacing review are still pending the shared app-artifact slot; this does not complete Slice 11.

## Next

1. Complete exact-head learned-screen keyboard and spacing captures in light and dark, then attach them to its PR.
2. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
3. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.
