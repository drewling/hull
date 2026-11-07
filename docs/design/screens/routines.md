# Routines

User job: "Run this every morning, or once on Friday." A list per project of recurring or one-off work for a seat. Product shape is in [ia.md](../ia.md) (Routines row). This file is the build target for the Slice 11 Routines fixes. Keep what ships: the bordered row list, New routine, Edit, Delete with confirm, Load more, schedule preview with timezone.

## Header

"Routines" title, project name muted, New routine as the one primary button on the right (disabled with a visible reason when the project has no seat: "Add a seat to this project before creating a routine."). A more menu (Ellipsis) in a row has a tooltip and Run now, Pause or Resume, Edit, then a divider and Delete in `status_error`.

## No project open

With `AppScreen::NoProject`, Routines shows the shared [No project state](no-project.md): same copy, Open folder, picker feedback and sign-in link. It shows no Routines title row, no New routine button and no routine-specific empty or error text. Once a project is open the normal list returns.

## Row

Square full-width list rows from `Theme::list_row`, 1 px `border` between, no inner card. Line 1: name (`BODY_SIZE`, truncating) and a status word at right (Active, Paused, Failed, in a fixed-width column so edges line up). Line 2 at `META_SIZE` `text_muted`: schedule in words ("Daily 9:00"), seat name ("Seat removed" when gone), last run, next run ("Next run pending" while loading). Compact width stacks line 2 into two short lines, never clips.

## Empty state

Shipped and correct, keep: the shared empty state with the Calendar icon, "No routines yet" and "Schedule work to run on its own, like a daily review." New routine stays in the header as the one primary button. An earlier old frame showed a blank list, treat that frame as stale. Re-capture from the shared dev build to confirm.

## Other states

- **Loading.** Skeleton rows, "Loading routines…" as accessible label.
- **Error.** "Couldn't load routines." with ghost small Retry. Paging failure: "Couldn't load more routines." inline with Retry at the list end.
- **Next-run preview failure.** Keep the routine row and show a small icon-only Retry beside the unavailable preview. Give it the accessible name and tooltip "Retry next-run preview". Keep the safe failure reason in the preview tooltip. A schedule that has no determinable future occurrence remains "Next run pending" and does not offer Retry.
- **Form.** Editing opens the existing dialog. Name required ("Add a name for this routine."), frequency, time, timezone, seat. Primary Save, ghost Cancel, Discard draft confirm.
- **Time field.** Labelled "Time" with a "local time" suffix beside it and a "Time zone: {zone}" line under it. When the zone is unknown, use the local offset, never a raw UTC string. A schedule whose time does not exist in its zone reads "Time unresolved" on the row, with the reason in its tooltip.
- **One-off rows.** A one-time routine reads "One-time · {date} {time}" on line 2, not a daily schedule.

## Keyboard

Up and Down move rows, Enter opens Edit, Cmd-N New routine, M or Shift-F10 opens the row menu, Esc closes dialogs and menus, Tab order header, list, Load more.

## Evidence

Window-only light and dark frames from the shared dev build: populated, empty, loading, error, long names, compact width, row menu open, delete confirm. Stills cannot prove hover or motion.

Code: `crates/app/src/routines_view.rs`, `routines_view/presentation.rs`.

## Menu and delete confirm

- **Row menu.** Show the shortcut hint beside the more button's tooltip ("More, M"), and show the shortcut next to an item only where one exists. The shipped menu lists Edit, Pause and Delete but not Run now, so the order above is the target, not what ships.
- **Delete confirm.** Title "Delete routine?", body names the routine in curly quotes and says it is removed from this project. The Delete button is a solid `status_error` fill with light text, the same weight as a primary button, and Cancel stays plain. A pale tint reads as disabled.
