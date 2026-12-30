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

## Every few hours
One series is one card, however many times it runs. Unrelated one-offs stay separate, even with the same name. Frames: `Routines · edit every few hours · run limit` and `· end time`, `· history open`, `· actions menu` (light and dark).

- **Editor:** Schedule gains **Every few hours**. It shows **Every (hours)** (whole number, 1 or more) beside it; **First run date** and **Time** with the existing time zone line; then **Ends**: **After runs** (with **Runs**, 1 or more) or **At a time** (**Date** and **Time**, inclusive, not before the first run). Same date picker, select, input, errors, Save and Discard draft as the other schedules. Errors sit under their field: “Enter a whole number of hours.”, “Enter at least 1 run.”, “Choose an end after the first run.” Editing keeps the runs already started; Runs cannot go below that.
- **Card:** the usual card. Schedule reads “Every 2 hours” (“Every hour” for 1). The status line carries progress on one line, truncating if needed: “· Active · 3 of 10 runs”, or with an end time “· Active · 3 runs · until Thu 8:45 PM”. Only scheduled runs count; Run now and skipped slots do not.
- **At the limit:** status “Finished” in place of Active, next run “—”, no Run now, and the menu drops Skip next run and Pause. It stays listed with its history until deleted.
- **Menu:** Open conversation, **Run history**, Edit, Skip next run, Pause or Resume, divider, Delete. Delete is how the remaining runs are cancelled, with the existing confirmation; there is no separate Cancelled state.
- **Run history:** opens inside the card under the metadata, like Result. It lists ended runs, scheduled and manual, newest first: the run’s timestamp (“Today 3:00 PM”) and Succeeded, Failed (error colour) or Interrupted. A run in progress stays in the card’s current-run status, not here. History is kept while the card exists, including after it finishes. Enter or click on a row opens that run’s conversation. Hide or Esc closes it and returns focus to the menu button. It pages with Load more, shows “No runs yet” when empty and “Couldn't load run history.” with Retry on failure.

## Keys
Up and Down move rows, Enter opens Edit, Cmd-N New routine, M or Shift-F10 opens the row menu, Esc closes dialogs and menus. Tab order: header, list, Load more.
