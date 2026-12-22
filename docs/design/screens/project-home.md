# Project home

The existing Project Home > Missions frames remain the visual reference. Slice Back changes its destination only.
Job: "What is this project doing and what's stuck?" One scrolling page (max width 880) for a project: header, Needs you, Underway, Missions and Delivered. Primary action: Message lead (Cmd-N). Section order and data are in [ia.md](../ia.md).

## Next version of these screens

Drawn, not built yet. Where this section and the rest of the page disagree, this section is the target. Frames: overview `98784255212` / `9972914062104`, result page `9972914305332` / `9972914305468`, mission page `9972914101439` / `9972914101605`, answered question `64424535620` / `9972914078452` (light / dark).

- **One row everywhere.** Needs you, Underway, Delivered, Missions, Slices, Files and Links share one bordered list. A row has an optional icon, a title, one muted line and one muted detail on the right. Titles and summaries cut to one line. Hover fills the row and follows the list's rounded corners. Clicking the row is the action.
- **Hide empty sections**, heading included.
- **Delivered** rows show the seat's icon, the outcome, one sentence and its age. Clicking opens the result page. Clear (×) shows on hover and keyboard focus. After clearing, the header action becomes "Undo". "Show cleared results" lives in the project menu. There is no Accept button and nothing expands in place.
- **Result page:** Back, title, "{seat} · {age}", Clear, Follow up, the report, then Files.
- **Missions** show "{n} waiting on you", "Working" or "Last update {date}". Never call a mission finished unless Hull records that it is.
- **Mission page** ends with its cost. Leave the line out when there is no cost. Token and cache counts belong in Usage.
- **Answered question:** seat and project (once when they are the same), the question, then "You answered {age}" with the full answer in the user's own words, then links by name and "Open {seat}'s chat".

## Layout
```
Header: name, folder · N seats · {w} working, {i} idle · cost      [Stop team] [Message lead]
If older data was moved aside, show its backup name in a persistent inline strip below the header with a keyboard-accessible Dismiss action; never cover the primary action.
(one muted project notice line, only when something is wrong)
NEEDS YOU
  Decide how seats are grouped                        Answer >
  5 more in Inbox                                           >
UNDERWAY
  o Investigate startup issue                         Queued
MISSIONS
  Hull v1 sidebar (link) ............................. 1 waiting on you
  User model (link)
DELIVERED
  Empty state copy
  Follow up  Accept
```
Active work rows share a bordered container; each completed result has its own bordered card. Mission and slice rows open a scoped view. Words are for a person: never "wake", "admission", "recovery", "lease" or "obligation".

## States
| State | What shows |
|---|---|
| Loading | Real header name; skeleton rows and counts per section, including three Delivered rows and a focusable "Loading results…" status |
| Error | "Couldn't load this project" with ghost Retry in place of sections; a failed section shows it alone. A Delivered read failure says "Couldn't load results" with Retry. |
| Empty | "Nothing running here yet" under Active work; no Inbox link, never "0 waiting"; no work and no cost reads "No cost yet" |
| Unknown cost | "Cost unknown", never $0; partial cost reads "At least $X"; several currencies are each listed. Unknown notes appear once per section, not per row |
| Live status unconfirmed | Header adds nothing after the count; one muted "Live status is unconfirmed." line |
| Seat status | Header counts and Active work come from one per-seat status: Running = working, Idle with nothing queued = idle, queued or pending work or an open question = waiting, failed, stale or unconfirmed = status unknown. Queued work is never counted as idle. Header reads "5 seats · 1 working · 1 waiting · 2 idle · 1 status unknown" and omits zero parts. |
| Project not ready | Status "Paused"; one notice: "Hull is getting this project ready. Scheduled work is paused while Hull retries." or "This project is unavailable. Scheduled work is on hold."; retry failure "Couldn't get this project ready. Try again." |
| Active work row | Dot, title, status word in an aligned column; line 2 joins the work kind (Project, Mission or Slice), "{n} waiting to start", question count, seat names with "·" and drops empty parts; no meta means one line; seat names appear once each ("Builder 1, Builder 2" for twins); recorded-only status reads "Running (last seen {age} ago)". Rows are inert (no hover, no Enter) until work detail exists. |
| Delivered | Pages of 5 completed results, unaccepted first, with Previous results and More results controls; the collapsed preview is plain text: it drops headings, bold, code marks and fences, and ends on a whole word with an ellipsis when cut. The outcome title takes the card's full width; quiet follow-up and Accept actions sit below its outcome/evidence. Show a focusable Accept button. Accept is an explicit user action; while pending it reads "Accepting…". After success, show "Accepted: {title}" and refresh the page; accepted rows read "Accepted" as muted text, not a button. Failure leaves Accept available and shows "Couldn't accept this result. Try again." |
| Needs you | Up to five questions, oldest first. A question opens it in the Inbox. When more remain, “{n} more in Inbox” opens the project Inbox. Hide the section when empty. |
| Missions | One "Missions" heading over a bordered list. The mission name is the link (accent colour) and its goal appears below when available. There is no "Mission" prefix or "Open" text. The whole row opens the mission, takes hover and a visible focus ring, and is a J/K and Enter stop. "{n} waiting on you" shows at the right only when n > 0. A row's delivery summary comes from the newest visible delivery in its scope, regardless of which Delivered page is open. Active work and its heading appear only when something is active; an idle project shows no Active work heading and no "0". |
| Scoped view | A mission return link reads "Back to {project}" and a slice return link reads "Back to mission", both left-aligned with the title, then the title and its muted mission goal when available, a "{n} waiting on you" link row to the Inbox (only when n > 0), Slices (names are links, each shows active work or a visible delivery and its own waiting count), Active work (only when active) and a muted usage line last; an idle mission drops the waiting row and Active work and prefixes the usage line with "Idle · "; Active work filtered to the scope, and the "{n} waiting on you" count links to the Inbox (a mission includes its slices); both empty reads "Nothing running here yet."; failure "Couldn't load this mission" with Retry; removed reads "This mission or slice is no longer available." |
| Stop team | A secondary button left of Message lead, only while a seat in the project is running. Tooltip "Stop every seat and drop waiting messages (⌘.)". It cancels every run, drops every waiting message and cancels that work's tasks, so no seat starts again and nothing is left waiting to start; while stopping it reads "Stopping…" and is disabled; a failure shows the toast "Couldn't stop the team. Try again." |
| Long and many | Titles truncate with a tooltip; Active work shows 8 rows then "Show all N" |

## Keys
Cmd-. stops the team while a seat is running (also the palette command "Stop team"). J and K move through questions, the Inbox link and missions in page order. Clicking a row selects and opens it just like pressing Enter on the focused row. Keep selection by row identity through refreshes and retries within the same project. Cmd-N opens the lead chat. Esc back to the sidebar. Completed-result Accept buttons are tabbable and activate with Enter or Space. In the scoped view Back is the first Tab stop.

### Reading and clearing results

Mission and slice rows summarize active work or a visible delivery. Clear shown in a mission or slice hides only that page and preserves earlier clears. Restore cleared is project-wide and lives on Project Home.

Lead with one sentence about the outcome. Keep coordination in the seat chat. If the same reply completes both the request and its return message with the same result, show the request once. Keep distinct reports. In Project home > Delivered and both scoped views, show independent public results under the slice name, and show only the latest version of each explicitly revised result, even when an earlier version was accepted. Clearing it also hides superseded versions. Use the same chevron as long teammate messages for a long title or report. Expand in place to read the original and open links. Keep evidence available. Clear (×) hides one result. Clear all hides deliveries through the displayed snapshot, across pages in this project. In a mission or slice, Clear shown hides only the displayed scoped outcomes. Offer Undo and keep Restore cleared available after reopening. These actions only change the view. They never accept work, notify a seat or erase history.

Open delivered files and saved evidence in the delivering seat’s existing File viewer, retaining the saved revision. See File viewer → Circular header controls.

### Project secrets

Open Secrets from the project menu. Show saved names above a variable name and a masked value. Select a name to replace or remove it without revealing the value. Save clears the fields for the next entry. Done closes the dialog. Store values in the local Keychain and make them available to every new shell command in this project. Explain the scope before saving. A beta.8 Exa key can be removed but never becomes a shell variable automatically.
