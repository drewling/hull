# Project home

Job: "What is this project doing and what's stuck?" One scrolling page in the [page frame](../ia.md#shared-patterns) for a project: header, Needs you, Underway, Missions and Delivered. Missions have no page of their own. Primary action: Message lead (Cmd-N). Section order and data are in [ia.md](../ia.md).

## Screens

Frames: overview `98784255212` / `9972914062104` (760: `9972914062323` / `98784255710`), nothing running `9972914102103` / `9972914102322` / `9972914102541`, delete mission `9972914350556`, result page `9972914305332` / `9972914305468`, answered question `64424535620` / `9972914078452` (light / dark).

- **One row everywhere.** Underway, Delivered, Missions, Files and Links share one bordered list; Needs you uses the shared [question row](../ia.md#shared-patterns). A row has an optional icon, a title, one muted line and one muted detail on the right. Titles and summaries cut to one line. Hover fills the row and follows the list's rounded corners. Clicking the row is the action; a control on the row, such as Clear or "…", does only its own.
- **Hide empty sections**, heading included.
- **Delivered** rows show the seat's icon, the outcome, one sentence and its age. Keep the parent folder as a label for relative files (north · stock.csv) so names stay distinct. Clicking opens the result page. On hover and keyboard focus, Clear (×) takes the date's place in the same trailing slot; nothing else moves and the two never overlap. After clearing, the header action becomes "Undo". "Show cleared results" lives in the project menu. There is no Accept button and nothing expands in place.
- **Result page:** "Back to {project}", title, "{seat} · {age}", Clear, Follow up, the report, then Files.
- **Missions** sit under one muted line: "A goal your lead splits into tasks and works until it is done." A row has a disclosure chevron, title, goal, then "{n} waiting on you" (when n > 0) and "{done} of {n} done · {date it last moved}", and a Quiet "…" button. The row expands in place; Return or Space toggles it.
- **Expanded mission:** "Done when {finish condition}" (left out when none is saved), then one row per task, every task, including finished ones whose result was cleared: title, seat, and "Done {date}", "Working", "Waiting on you", "Failed" or "Not started". A task row opens its result, else its seat chat, and is inert when neither exists. A mission with no tasks reads "No tasks yet."
- **Finished missions:** when nothing is left to do, the row is muted and sorts after the others. Never call a mission finished unless Hull records that it is.
- **Delete mission** (in "…", error colour) opens one confirmation, "Delete mission?" / "“{title}” and its unfinished tasks are removed. Finished results and chats stay." When work is running, add "Work is still running and will stop." and the button reads "Stop and delete". Agents keep their existing way to remove missions. A failed delete keeps the row and says so.
- **Answered question:** seat and project (once when they are the same), the question, then "You answered {age}" with the full answer in the user's own words, then links by name and "Open {seat}'s chat".

## Layout
```
{project}                                        [Stop team] [Message lead]
Builder waiting on you · Reviewer failed · 1 working · $0.12
If older data was moved aside, show its backup name in a persistent inline strip below the header with a keyboard-accessible Dismiss action; never cover the primary action.
(one muted project notice line, only when something is wrong)
NEEDS YOU
  [seat] Which install method should come first?          12m
         Builder
UNDERWAY
  o Find why startup is slow                          Working
MISSIONS
  A goal your lead splits into tasks and works until it is done.
  > Faster first launch ...... 1 waiting on you · 1 of 4 done  …
  v Release checklist ................... 2 of 3 done · 12 Dec  …
      Done when every release passes the same checks on a clean Mac.
      Check install instructions  Builder            Done 12 Dec
      Sign the build  Builder                        Not started
DELIVERED                                          Clear all
  o Install instructions checked                       2h ago
    They work on a clean Mac.
  [Show more]
```
Missions sit above Delivered so a growing result list never pushes them out of sight. Words are for a person: never "wake", "admission", "recovery", "lease" or "obligation".

**Header facts.** One line, facts separated by dots, holding only what needs the user or says something is happening. Seats that need the user lead, as Default buttons labelled in their status colour: "{seat} waiting on you", "{seat} failed" or "{seat} interrupted" ("{n} failed" for several); each opens the first of them. Then "{n} working" (when n > 0) and the cost. A quiet project has no line: no folder, seat count, idle or queued summary, and no loading placeholders. Cost shows from one cent: "$0.12", or "At least $0.12" when some responses had no price; never "$0.00", "Cost unknown", "Tokens only" or "No cost yet". A failed read says so here with Retry.

## States
| State | What shows |
|---|---|
| Loading | Real header name; skeleton rows per section, including three Delivered rows and a focusable "Loading results…" status |
| Error | "Couldn't load this project" with ghost Retry in place of sections; a failed section shows it alone. A Delivered read failure says "Couldn't load results" with Retry. |
| Empty | A section with nothing in it is left out, heading included. A project with nothing at all shows the shared [empty state](../ia.md#shared-patterns): "Nothing here yet" / "Message the lead to start some work." |
| Live status unconfirmed | One muted "Live status is unconfirmed." line; no working count or attention links. |
| Project not ready | Status "Paused"; one notice: "Hull is getting this project ready. Scheduled work is paused while Hull retries." or "This project is unavailable. Scheduled work is on hold."; retry failure "Couldn't get this project ready. Try again." |
| Underway row | The first seat's icon, title and seat names, with the status word on the right; seat names appear once each ("Builder 1, Builder 2" for twins); recorded-only status reads "Running (last seen {age} ago)". Work the recipient has read while busy with something else shows its name and "Added to current work", never "Status unknown", which is only for work Hull cannot read. A row opens its seat and is inert when no seat is known. |
| Delivered | Five results, newest first, then one "Show more" button that appends five more; no pager and no automatic loading on scroll. It shows the Hull spinner while loading and "Couldn't load more results." with Retry on failure, keeping what is shown. The title is the first sentence of the result and the muted line the next one, without headings, Markdown or file paths; a report that is only a heading is titled with the heading's text. No schema holds either. The result page shows the whole report and its files; a long report scrolls with the page. Accepted results keep showing. A failed clear says so under the list, or beside Clear on the result page. |
| Needs you | Up to five questions, oldest first. A question opens it in the Inbox. When more remain, “{n} more in Inbox” opens the project Inbox. Hide the section when empty. |
| Missions | Loads with the page; a failed read says "Couldn't load missions" with Retry. |
| Stop team | A secondary button left of Message lead, only while a seat in the project is running. Tooltip "Stop every seat and drop waiting messages (⌘.)". It cancels every run, drops every waiting message and cancels that work's tasks, so no seat starts again and nothing is left waiting to start; while stopping it reads "Stopping…" and is disabled; a failure shows the toast "Couldn't stop the team. Try again." |
| Long and many | Titles truncate with a tooltip; Active work shows 8 rows then "Show all N" |

## Keys
Cmd-. stops the team while a seat is running (also the palette command "Stop team"). J and K move through questions, the Inbox link and missions in page order; Right and Left expand and collapse a mission. Clicking a row selects and opens it just like pressing Enter on the focused row. Keep selection by row identity through refreshes and retries within the same project. Cmd-N opens the lead chat. Esc back to the sidebar. Delivered rows, their Clear and the result page's controls are tabbable; Back returns focus to the row that was open. On a result page Back is the first Tab stop.

### Reading and clearing results

Show cleared results is project-wide.

Seats lead with one sentence about the outcome and keep coordination in the chat. If the same reply completes both the request and its return message with the same result, show the request once. Keep distinct reports. Show only the latest version of each explicitly revised result, even when an earlier version was accepted. Clearing it also hides superseded versions. Clear (×) hides one result. Clear all hides deliveries through the displayed snapshot, including results not loaded yet. Undo sits where Clear all was. These actions only change the view. They never accept work, notify a seat or erase history.

Open delivered files and saved evidence in the delivering seat’s existing File viewer, retaining the saved revision. See File viewer → Circular header controls.

### Project secrets

Open Secrets from the project menu. Show saved names above a variable name and a masked value. Select a name to replace or remove it without revealing the value. Save clears the fields for the next entry. Done closes the dialog. Store values in the local Keychain and make them available to every new shell command in this project. Explain the scope before saving. A beta.8 Exa key can be removed but never becomes a shell variable automatically.
