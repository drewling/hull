# Project home

The existing Project Home > Missions frames remain the visual reference. Slice Back changes its destination only.
Job: "What is this project doing and what's stuck?" One scrolling page (max width 880) for a project: header, Needs you, Underway, Missions and Delivered. Primary action: Message lead (Cmd-N). Section order and data are in [ia.md](../ia.md).

## Screens

Frames: overview `98784255212` / `9972914062104`, result page `9972914305332` / `9972914305468`, mission page `9972914101439` / `9972914101605`, answered question `64424535620` / `9972914078452` (light / dark).

- **One row everywhere.** Needs you, Underway, Delivered, Missions, Slices, Files and Links share one bordered list. A row has an optional icon, a title, one muted line and one muted detail on the right. Titles and summaries cut to one line. Hover fills the row and follows the list's rounded corners. Clicking the row is the action.
- **Hide empty sections**, heading included.
- **Delivered** rows show the seat's icon, the outcome, one sentence and its age. Keep the parent folder as a label for relative files (north · stock.csv) so names stay distinct. Clicking opens the result page. Clear (×) shows on hover and keyboard focus. After clearing, the header action becomes "Undo". "Show cleared results" lives in the project menu. There is no Accept button and nothing expands in place.
- **Result page:** Back, title, "{seat} · {age}", Clear, Follow up, the report, then Files.
- **Missions** show "{n} waiting on you", "Working" or "Last update {date}". Never call a mission finished unless Hull records that it is.
- **Mission page** ends with its cost. Leave the line out when there is no amount to show. Token and cache counts belong in Usage.
- **Answered question:** seat and project (once when they are the same), the question, then "You answered {age}" with the full answer in the user's own words, then links by name and "Open {seat}'s chat".

## Layout
```
Header: name, then attention · folder · N seats · {w} working · cost      [Stop team] [Message lead]
If older data was moved aside, show its backup name in a persistent inline strip below the header with a keyboard-accessible Dismiss action; never cover the primary action.
(one muted project notice line, only when something is wrong)
NEEDS YOU
  Decide how seats are grouped                        Answer >
  5 more in Inbox                                           >
UNDERWAY
  o Investigate startup issue                         Queued
DELIVERED                                          Clear all
  o Install instructions checked                     2h ago
    They work on a clean Mac.
MISSIONS
  Faster first launch ...................... 1 waiting on you
  Release checklist ........................ Last update 12 Dec
```
Mission and slice rows open a scoped view. Words are for a person: never "wake", "admission", "recovery", "lease" or "obligation".

## States
| State | What shows |
|---|---|
| Loading | Real header name; skeleton rows and counts per section, including three Delivered rows and a focusable "Loading results…" status |
| Error | "Couldn't load this project" with ghost Retry in place of sections; a failed section shows it alone. A Delivered read failure says "Couldn't load results" with Retry. |
| Empty | A section with nothing in it is left out, heading included; a mission with no slices, work or deliveries reads "Nothing running here yet."; never "0 waiting"; a quiet project's header has only its folder and seat count |
| Cost | Shown only when there is an amount: never $0, "unknown" or "none yet". Partial cost reads "At least $X"; several currencies are each listed. |
| Live status unconfirmed | Header adds nothing after the count; one muted "Live status is unconfirmed." line |
| Seat status | The header and Active work come from one per-seat status. Seats that need the user lead the header as quiet buttons in their status colour: "{seat} waiting on you", "{seat} failed", "{seat} interrupted", or "{n} failed" for several; Click or Return opens the first of them. The seat count then reads "5 seats · 1 working · 1 queued · 1 status unknown", omitting zero parts. Idle seats are not mentioned. Queued work is never idle. |
| Project not ready | Status "Paused"; one notice: "Hull is getting this project ready. Scheduled work is paused while Hull retries." or "This project is unavailable. Scheduled work is on hold."; retry failure "Couldn't get this project ready. Try again." |
| Underway row | The first seat's icon, title and seat names, with the status word on the right; seat names appear once each ("Builder 1, Builder 2" for twins); recorded-only status reads "Running (last seen {age} ago)". A row opens its seat and is inert when no seat is known. |
| Delivered | Pages of 5 results, newest first, with Previous results and More results controls. The title is the first sentence of the result and the muted line the next one, without headings, Markdown or file paths. No schema holds either. The result page shows the whole report and its files; a long report scrolls with the page. Accepted results keep showing. A failed clear says so under the list, or beside Clear on the result page. |
| Needs you | Up to five questions, oldest first. A question opens it in the Inbox. When more remain, “{n} more in Inbox” opens the project Inbox. Hide the section when empty. |
| Missions | The goal is the muted line. The right side reads "{n} waiting on you", else "Working" while a seat in the mission runs, else "Last update {date}" from its newest visible delivery, else nothing. The row is a J/K and Enter stop. |
| Scoped view | Back reads "Back to {project}" or "Back to mission", then the title and muted mission goal, a "{n} waiting on you" row to the Inbox (only when n > 0), Slices, Underway, Delivered and the mission's cost ("$0.12 so far"), each only when it has something; failure "Couldn't load this mission" with Retry; removed reads "This mission or slice is no longer available." |
| Stop team | A secondary button left of Message lead, only while a seat in the project is running. Tooltip "Stop every seat and drop waiting messages (⌘.)". It cancels every run, drops every waiting message and cancels that work's tasks, so no seat starts again and nothing is left waiting to start; while stopping it reads "Stopping…" and is disabled; a failure shows the toast "Couldn't stop the team. Try again." |
| Long and many | Titles truncate with a tooltip; Active work shows 8 rows then "Show all N" |

## Keys
Cmd-. stops the team while a seat is running (also the palette command "Stop team"). J and K move through questions, the Inbox link and missions in page order. Clicking a row selects and opens it just like pressing Enter on the focused row. Keep selection by row identity through refreshes and retries within the same project. Cmd-N opens the lead chat. Esc back to the sidebar. Delivered rows, their Clear and the result page's controls are tabbable; Back returns focus to the row that was open. In the scoped view Back is the first Tab stop.

### Reading and clearing results

Clear shown in a mission or slice hides only that page and preserves earlier clears. Show cleared results is project-wide.

Seats lead with one sentence about the outcome and keep coordination in the chat. If the same reply completes both the request and its return message with the same result, show the request once. Keep distinct reports. Show only the latest version of each explicitly revised result, even when an earlier version was accepted. Clearing it also hides superseded versions. Clear (×) hides one result. Clear all hides deliveries through the displayed snapshot, across pages in this project. Undo sits where Clear all was. These actions only change the view. They never accept work, notify a seat or erase history.

Open delivered files and saved evidence in the delivering seat’s existing File viewer, retaining the saved revision. See File viewer → Circular header controls.

### Project secrets

Open Secrets from the project menu. Show saved names above a variable name and a masked value. Select a name to replace or remove it without revealing the value. Save clears the fields for the next entry. Done closes the dialog. Store values in the local Keychain and make them available to every new shell command in this project. Explain the scope before saving. A beta.8 Exa key can be removed but never becomes a shell variable automatically.
