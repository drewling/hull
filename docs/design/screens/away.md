# Away briefing
Job: "What happened while I was gone?" Opens once after a successful return, only when there is recorded activity or something waiting; read it, open anything that needs me, press Done.
Primary action: Done (ghost button, Esc does the same); nothing here is a commit.

## Layout
```text
While you were away                                  [Done]
Away since {time} · Returned {time}
(status note if Away status is unknown, waiting colour)
Only recorded activity is shown.
Waiting
[seat] Which support channel should launch first?    1m
       Reviewer · Hull
Updates
Work completed / failure / blocked ... (kind label)     [Open]
Why: recorded reason · result or detail
Project activity · Task activity   3 evidence items
```
It uses the [page frame](../ia.md#shared-patterns). Waiting is the shared [question row](../ia.md#shared-patterns): the whole row opens the question, with no Open button and no "Waiting for a response" label. Rows are newest first, one list, one scroll area. Older rows load a page at a time from a ghost Load more at the list end. Reopening is explicit and keeps the user's project, draft and navigation. Each open question appears once, under Waiting only: it is not repeated in Updates as a blocker, no raw decision ID shows, and it is not reported as new on each return. The whole row opens that question. Clearing or closing the briefing does not withdraw or answer it; an answered or withdrawn question and its blocker stop appearing.

## States
| State | What shows |
|---|---|
| Loading | "Loading what happened while you were away..." under the interval line; header and Done real. |
| Loaded | Loaded rows, newest first. A ghost "Load more" sits at the list end while more pages exist; no control on the last page. |
| Loading more | Load more becomes disabled with the Hull spinner and "Loading more…" as its label; loaded rows stay in place and no second request starts while it runs. Only one page request is in flight at a time. |
| Load more failed | Keep loaded rows; at the list end "Couldn't load more items." with Retry. Retry is enabled again only after the failed request has returned. |
| Empty | The shared empty state: "Nothing to show" / "No recorded updates or waiting items for this time away." |
| No interval | "No time away recorded yet." |
| Failed, nothing loaded | "Could not load what happened while you were away." with Retry. Never looks like empty. |
| Refresh failed | Keep loaded rows; after them "Some items could not be loaded." with Retry. |
| Status unknown | One line naming the known cause in plain words, never a raw error. |
| Row kinds | Kind labels: "Work completed", "Decision answered", "A failure was recorded", "Work is blocked", "Interrupted by a restart". Waiting questions have no kind label. Failure shows an error mark, blocked and interrupted a waiting mark; their text is full strength, completed and answered muted with no mark. Never call an interrupted or failed item successful. |
| Row detail | Line 1 is the recorded summary, else the kind label (then no second line). "Why" only if recorded, never inferred. References joined with " · ", one line, truncating. Rows with no target have no hover and are not tab stops. A completed result's report renders as Markdown with inert links and no images; Open leads to the full work. |
| Long content | Summary and reason wrap to two lines at most; references truncate. At about 700 wide the title may wrap before Done does. Fifty rows scroll inside the page. |

## Keys
Focus lands on Done on open; Tab goes Done, question rows and actionable update rows (Enter or Space), then Load more or Retry at the list end. Enter or Space on Load more starts one request; while it is in flight the control is disabled and ignores Enter, Space and clicks. Focus stays on the control after the page appends, or moves to the first new row if the control is gone. Done returns focus to the previous destination.
If Settings opens the briefing and opens Settings again, the original Settings visit returns. Back then returns to the original destination and focus.
The switch stays in the sidebar footer; the floating "Away is on" badge shows only in Settings, where that switch is out of sight.
Reference: [Plane Inbox](../references/mobbin/10-plane-inbox.webp), [Plain overview](../references/mobbin/14-plain-project-overview.webp)
