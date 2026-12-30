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
| Edit form | Existing dialog: name (required, "Add a name for this routine."), seat, schedule (see Repeats and ends), "Time" with a "local time" suffix and "Time zone: {zone}" under it (unknown zone uses the local offset, never raw UTC), then default-off **Deliver each report**. Turning it on is the explicit request to surface each completed run in Delivered; otherwise routine work stays in its history. Save primary, ghost Cancel, Discard draft confirm |

## Repeats and ends
How often a routine runs is separate from when it stops. One series is one card, however many times it runs; unrelated one-offs stay separate, even with the same name. Frames: the `Routine / Task form` states, `Routines · edit repeat · run limit` and `· end time`, `· history open` and `· actions menu` (light and dark).

- **Schedule:** **Once** or **Repeats**. Once keeps only Date and Time and never shows Ends.
- **Every:** a whole number of 1 or more and a unit: **minutes, hours, days, weeks, months** (the unit reads singular for 1). New routines default to Once; choosing Repeats starts at every 1 day.
- **Calendar choices:** weeks show **Days** (at least one day), months show **Day of month** (1–31; a month without that day is skipped, never moved). Minutes and hours show neither. Weekdays is Weeks with Mon–Fri.
- **Starts:** date and **Time**, with “Time zone: {zone}” beside the time. The first run is the first matching slot at or after this.
- **Clock:** days, weeks and months keep the local clock time across clock changes; minutes and hours are elapsed time. For an existing calendar routine with no stored start date, **Starts** shows the local date of the saved next slot, or today when there is no slot left.
- **Ends:** **Never** (default) · **After runs** (**Runs**, 1 or more) · **On date** (**End date** and **End time**, inclusive, not before the first run). Ends shows only the fields of the chosen option.
- **Summary:** one muted line above Save says the whole schedule in plain words with the next run, e.g. “Every 2 hours until Fri, Jan 1 at 5:00 PM. Next run today at 11:00 AM.” It follows every edit. When a field is invalid the line is hidden; if the limit is already reached it reads “No runs left. It will be saved as Finished.”
- **Errors**, each under its field, Save disabled: “Enter a whole number.”, “Choose at least one day.”, “Enter at least 1 run.”, “This routine has already run {N} times.”, “Choose an end after the first run.”, “Enter a valid local time, such as 09:00.”
- **Editing a series:** runs already started are kept. Runs may equal that number (the routine finishes) but not be lower. Changing the frequency or Ends does not reset the count. Only scheduled runs count; Run now and skipped slots do not, and several missed slots caught up once count once.
- **Existing routines** open unchanged: Daily is every 1 day, Weekdays and Weekly are every 1 week with their days, Monthly is every 1 month with its day, all ending Never; “every N hours” keeps its start and its limit.
- **Card:** Schedule reads “Every 15 minutes”, “Every week · Mon 9:00 AM”, “Every month · day 30”, “Once · Fri, Nov 27 9:00 AM”; weekdays reads “Weekdays 9:00 AM”. Progress sits on the status line, truncating if needed: “· Active · 3 of 8 runs”, or “· Active · until Fri, Jan 1 5:00 PM”. Never shows nothing extra.
- **At the limit:** status “Finished”, next run “—”, no Run now, and the menu drops Skip next run and Pause. It stays listed with its history until deleted.
- **Menu:** Open conversation, **Run history**, Edit, Skip next run, Pause or Resume, divider, Delete. Delete is how the remaining runs are cancelled, with the existing confirmation; there is no separate Cancelled state.
- **Run history:** opens inside the card under the metadata, like Result. It lists ended runs, scheduled and manual, newest first: the run’s timestamp (“Today 3:00 PM”) and Succeeded, Failed (error colour) or Interrupted. A run in progress stays in the card’s current-run status, not here. History is kept while the card exists, including after it finishes. Enter or click on a row opens that run’s conversation. Hide or Esc closes it and returns focus to the menu button. It pages with Load more, shows “No runs yet” when empty and “Couldn't load run history.” with Retry on failure.

## Keys
Up and Down move rows, Enter opens Edit, Cmd-N New routine, M or Shift-F10 opens the row menu, Esc closes dialogs and menus. Tab order: header, list, Load more.
