# Project home
Job: "What is this project doing and what's stuck?" One scrolling page (max width 880) for a project: header, Active work, Completed results, Needs you. Primary action: New work (Cmd-N). Section order and data are in [ia.md](../ia.md).

## Layout
```
Header: name, folder · N seats · {w} working, {i} idle · cost      [New work]
(one muted project notice line, only when something is wrong)
ACTIVE WORK · n                                     Some details unavailable
  o Title ............................................ Waiting on you
    Mission · 2 questions · Builder
NEEDS YOU · 5 of 11                                          Show all 11
  Question text ...................................... Answer
    Reviewer · waiting 2h
```
Both sections share one bordered container. Mission and slice rows open a scoped view with the same two sections. Words are for a person: never "wake", "admission", "recovery", "lease" or "obligation".

## States
| State | What shows |
|---|---|
| Loading | Real header name; skeleton rows and counts per section, including three Completed results rows and a focusable "Loading results…" status |
| Error | "Couldn't load this project" with ghost Retry in place of sections; a failed section shows it alone. A completed-results failure says "Couldn't load completed results" with Retry. |
| Empty | "Nothing running here yet" under Active work; no Needs you section, never "Needs you · 0"; no work and no cost reads "No cost yet" |
| Unknown cost | "Cost unknown", never $0; partial cost reads "At least $X"; several currencies are each listed. Unknown notes appear once per section, not per row |
| Live status unconfirmed | Header adds nothing after the count; one muted "Live status is unconfirmed." line |
| Seat status partly known | "5 seats · 0 working · 4 idle · 1 status unknown"; unknown is never folded into idle |
| Project not ready | Status "Paused"; one notice: "Hull is getting this project ready. Scheduled work is paused while Hull retries." or "This project is unavailable. Scheduled work is on hold."; retry failure "Couldn't get this project ready. Try again." |
| Active work row | Dot, title, status word in an aligned column; line 2 joins the work kind (Project, Mission or Slice), "{n} waiting to start", question count, seat names with "·" and drops empty parts; no meta means one line; seat names appear once each ("Builder 1, Builder 2" for twins); recorded-only status reads "Running (last seen {age} ago)". Rows are inert (no hover, no Enter) until work detail exists. |
| Completed results | Pages of 5 completed tasks, unaccepted first, with Previous results and More results controls; show title and result summary, plus a focusable Accept button. Accept is an explicit user action; while pending it reads "Accepting…". After success, show "Accepted: {title}" and refresh the page; accepted rows read "Accepted" as muted text, not a button. Failure leaves Accept available and shows "Couldn't accept this result. Try again." |
| Needs you preview | 5 newest rows, each ending in a ghost "Answer"; the whole row opens the decision; heading "Needs you · 5 of 11", action "Show all 11" then "Show fewer" |
| More pages exist | Total unknown: "Needs you · 5 shown", action "Show all loaded" plus "See all in Inbox"; once all loaded the normal counts return |
| Scoped view | "Back to project", title, "{n} waiting on you", usage line, slices for a mission; Needs you then Active work, each filtered to the scope (a mission includes its slices); both empty reads "Nothing running here yet."; failure "Couldn't load this mission" with Retry; removed reads "This mission or slice is no longer available." |
| Long and many | Titles truncate with a tooltip; Active work shows 8 rows then "Show all N" |

## Keys
J and K move through selectable rows in page order, Enter opens the row, Cmd-N New work, Esc back to the sidebar. Completed-result Accept buttons are tabbable and activate with Enter or Space. In the scoped view Back is the first Tab stop.
