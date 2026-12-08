# Project home
Job: "What is this project doing and what's stuck?" One scrolling page (max width 880) for a project: header, Active work, one Inbox link, and Completed results. Primary action: Message lead (Cmd-N). Section order and data are in [ia.md](../ia.md).

## Layout
```
Header: name, folder · N seats · {w} working, {i} idle · cost      [Stop team] [Message lead]
If older data was moved aside, show its backup name in a persistent inline strip below the header with a keyboard-accessible Dismiss action; never cover the primary action.
(one muted project notice line, only when something is wrong)
ACTIVE WORK · n
  o Title ............................................ Waiting on you
    Mission · 2 questions · Builder
  5 waiting in Inbox                                   >
```
Active work rows share a bordered container; each completed result has its own bordered card. Mission and slice rows open a scoped view. Words are for a person: never "wake", "admission", "recovery", "lease" or "obligation".

## States
| State | What shows |
|---|---|
| Loading | Real header name; skeleton rows and counts per section, including three Completed results rows and a focusable "Loading results…" status |
| Error | "Couldn't load this project" with ghost Retry in place of sections; a failed section shows it alone. A completed-results failure says "Couldn't load completed results" with Retry. |
| Empty | "Nothing running here yet" under Active work; no Inbox link, never "0 waiting"; no work and no cost reads "No cost yet" |
| Unknown cost | "Cost unknown", never $0; partial cost reads "At least $X"; several currencies are each listed. Unknown notes appear once per section, not per row |
| Live status unconfirmed | Header adds nothing after the count; one muted "Live status is unconfirmed." line |
| Seat status | Header counts and Active work come from one per-seat status: Running = working, Idle with nothing queued = idle, queued or pending work or an open question = waiting, failed, stale or unconfirmed = status unknown. Queued work is never counted as idle. Header reads "5 seats · 1 working · 1 waiting · 2 idle · 1 status unknown" and omits zero parts. |
| Project not ready | Status "Paused"; one notice: "Hull is getting this project ready. Scheduled work is paused while Hull retries." or "This project is unavailable. Scheduled work is on hold."; retry failure "Couldn't get this project ready. Try again." |
| Active work row | Dot, title, status word in an aligned column; line 2 joins the work kind (Project, Mission or Slice), "{n} waiting to start", question count, seat names with "·" and drops empty parts; no meta means one line; seat names appear once each ("Builder 1, Builder 2" for twins); recorded-only status reads "Running (last seen {age} ago)". Rows are inert (no hover, no Enter) until work detail exists. |
| Completed results | Pages of 5 completed tasks, unaccepted first, with Previous results and More results controls; show title and result summary, plus a focusable Accept button. Accept is an explicit user action; while pending it reads "Accepting…". After success, show "Accepted: {title}" and refresh the page; accepted rows read "Accepted" as muted text, not a button. Failure leaves Accept available and shows "Couldn't accept this result. Try again." |
| Inbox link | One row "{n} waiting in Inbox" ("1 waiting in Inbox") that opens the Inbox on Waiting on you; shown only when n > 0, never "0 waiting"; unknown count shows nothing. Project home never lists questions; answer them in the Inbox or inline in the thread. |
| Scoped view | "Back to project", title, "{n} waiting on you", usage line, slices for a mission; Active work filtered to the scope, and the "{n} waiting on you" count links to the Inbox (a mission includes its slices); both empty reads "Nothing running here yet."; failure "Couldn't load this mission" with Retry; removed reads "This mission or slice is no longer available." |
| Stop team | A secondary button left of Message lead, only while a seat in the project is running. Tooltip "Stop every seat and drop waiting messages (⌘.)". It cancels every run, drops every waiting message and cancels that work's tasks, so no seat starts again and nothing is left waiting to start; while stopping it reads "Stopping…" and is disabled; a failure shows the toast "Couldn't stop the team. Try again." |
| Long and many | Titles truncate with a tooltip; Active work shows 8 rows then "Show all N" |

## Keys
Cmd-. stops the team while a seat is running (also the palette command "Stop team"). J and K move through selectable rows in page order, Enter on the Inbox link opens the Inbox, Cmd-N opens the lead chat, Esc back to the sidebar. Completed-result Accept buttons are tabbable and activate with Enter or Space. In the scoped view Back is the first Tab stop.
