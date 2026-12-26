# Routines
Job: "Run this every morning, or once on Friday." A per-project list of recurring or one-off work for a seat. Product shape is in [ia.md](../ia.md).
Primary action: New routine in the header (Cmd-N).

## Layout
The [page frame](../ia.md#shared-patterns): a "Back to {project}" button (it replaces the breadcrumb), then the title with New routine on its line.
```
[<- Back to Hull]
Routines                                            [New routine]
Work that runs on a schedule
------------------------------------------------------------
Name ........................................... Active
  Daily 9am · Builder · last run today 9am · next run Tue 9am
------------------------------------------------------------
Name ........................................... Paused        [...]
  One-time · Fri 2pm · Builder · next run Fri 2pm
                                                   [Load more]
```
Row menu (tooltip "More, M"): Run now, Pause or Resume, Edit, divider, Delete in the error colour. Delete confirm: "Delete routine?", names the routine in curly quotes, says it is removed from this project, solid error-fill Delete, plain Cancel.

## States
| State | What shows |
|---|---|
| No project open | The shared [No project state](no-project.md) only: no title row, no New routine, no routine text |
| No seat | New routine disabled with visible reason "Add a seat to this project before creating a routine." |
| Empty | Calendar icon, "No routines yet", "Schedule work to run on its own, like a daily review."; New routine stays in the header |
| Loading | Skeleton rows, accessible label "Loading routines…" |
| Error | "Couldn't load routines." with ghost Retry; paging failure "Couldn't load more routines." inline with Retry at the list end |
| Queued or running | Show In progress in the run status cell and disable Run now until the saved request ends, including after a project switch or restart. |
| One-time schedule | Shows its full local date and time after an early Run now. A scheduled occurrence for the current revision leaves the next-run cell blank because its result is shown alongside it. An unrun deadline after its catch-up window reads "Expired". |
| Partial or unknown | Seat gone reads "Seat removed"; no stored schedule reads "Next run pending"; a time that does not exist in its zone reads "Time unresolved" with the reason in the tooltip |
| Long and narrow | Name truncates; line 2 stacks into two short lines, never clips |
| Edit form | Existing dialog: name (required, "Add a name for this routine."), frequency, seat, "Time" with a "local time" suffix and "Time zone: {zone}" under it (unknown zone uses the local offset, never raw UTC), then default-off **Deliver each report**. Turning it on is the explicit request to surface each completed run in Delivered; otherwise routine work stays in its history. Save primary, ghost Cancel, Discard draft confirm |

## Keys
Up and Down move rows, Enter opens Edit, Cmd-N New routine, M or Shift-F10 opens the row menu, Esc closes dialogs and menus. Tab order: header, list, Load more.
