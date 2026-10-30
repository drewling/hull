# Routines

User job: "Run this every morning, or once on Friday." A list per project of recurring or one-off work for a seat. Product shape is in [ia.md](../ia.md) (Routines row). This file is the build target for the Slice 11 Routines fixes. Keep what ships: the bordered row list, New routine, Edit, Delete with confirm, Load more, schedule preview with timezone.

References: Codex automations list (name, schedule in words, next run, state), Linear project list (quiet rows). Learn only from Zed.

## Header

"Routines" title, project name muted, New routine as the one primary button on the right (disabled with a visible reason when the project has no seat: "Add a seat to this project before creating a routine."). A more menu (Ellipsis) in a row has a tooltip and Run now, Pause or Resume, Edit, then a divider and Delete in `status_error`.

## Row

Square full-width list rows from `Theme::list_row`, 1 px `border` between, no inner card. Line 1: name (`BODY_SIZE`, truncating) and a status word at right (Active, Paused, Failed, in a fixed-width column so edges line up). Line 2 at `META_SIZE` `text_muted`: schedule in words ("Daily 9:00"), seat name ("Seat removed" when gone), last run, next run ("Next run pending" while loading). Compact width stacks line 2 into two short lines, never clips.

## Empty state

When there are no routines: one centered block in the list area. Title "No routines yet", one muted line "Run something on a schedule, like a morning summary.", and a primary-styled New routine button (same button as the header, which is hidden while empty so there is one). No illustration, no placeholder card. This replaces any older frame that showed a blank list.

## Other states

- **Loading.** Skeleton rows, "Loading routines…" as accessible label.
- **Error.** "Couldn't load routines." with ghost small Retry. Paging failure: "Couldn't load more routines." inline with Retry at the list end.
- **Form.** Editing opens the existing dialog. Name required ("Add a name for this routine."), frequency, time, timezone, seat. Primary Save, ghost Cancel, Discard draft confirm.

## Keyboard

Up and Down move rows, Enter opens Edit, Cmd-N New routine, M or Shift-F10 opens the row menu, Esc closes dialogs and menus, Tab order header, list, Load more.

## Evidence

Window-only light and dark frames at the exact head: populated, empty, loading, error, long names, compact width, row menu open, delete confirm. Stills cannot prove hover or motion.

Code: `crates/app/src/routines_view.rs`, `routines_view/presentation.rs`.
