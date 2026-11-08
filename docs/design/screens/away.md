# Away briefing

**Job:** "What happened while I was gone?" (ia.md, Away briefing). Read it once, open anything that needs me, press Done.

**Behaviour is decided elsewhere.** The [Slice 07 SPEC](../../../missions/hull-v1/slices/07-autonomy/SPEC.md) and [PROGRESS](../../../missions/hull-v1/slices/07-autonomy/PROGRESS.md) own when the briefing opens, dismissal and reopen. This file specifies its presentation. Target, not evidence that it ships.

**Closest references.** [plane-project-overview](../references/plane-project-overview.jpg) and [mercury-setup-checklist](../references/mercury-setup-checklist.jpg) (ia.md), and the existing Inbox list for rows. Hull's own Inbox row, `theme.list_row`, `error_state`, `loading_state` and `empty_state` in `components/list_state.rs` are the pieces to use. No reference app has a "while you were away" page, so this follows Hull's list screens.

## Layout, top to bottom

Content column, `CHAT_COLUMN_MAX_WIDTH` (720), centred, same side padding as Project Home.

1. **Header row.** Title "While you were away" (`PAGE_TITLE_SIZE`, `PAGE_TITLE_LINE`, semibold, `text`). On the right the ghost "Done" button (`CONTROL_HEIGHT_SM`, ghost, not default weight). Done is the only primary-position action, and it is a ghost because nothing here is a commit. Done is the first tab stop and Escape does the same as Done.
2. **Interval line.** One `META_SIZE` `text_muted` line: "Away since {time}" and, when returned, " · Returned {time}". Times use the app's local format (`format::local_month_day_time`), not a raw UTC string. If the time zone differs from the user's, nothing extra, the local form is enough.
3. **Status note.** Only when Away status is unavailable or unknown, one `META_SIZE` `status_waiting` line. Show the known cause in plain words, never an interpolated raw error.
4. **Scope note.** One visible `META_SIZE` `text_muted` line under the interval: "Only recorded activity is shown." Final copy from product-partner. It stays on the page, never an icon-only tooltip, so it is reachable by keyboard and screen reader. It describes scope, not a claim that every event or reference was captured. It wraps naturally and must not push the first row below the fold at 700 px. It is separate from the partial-load failure message.
5. **Rows**, in recorded order, newest first unless the Runtime order says otherwise.
6. **Footer.** "{count} shown" (`META_SIZE` `text_muted`) and the ghost "Load more" together, left aligned, directly under the last row. Only while more pages exist.

## Row

Full width, `min_h` like the Inbox decision row (68, can grow for large text), `py_2`, bottom hairline `border`, no card, no outline. Not clickable as a whole row unless it has a target, so no hover fill on rows without an action.

- Line 1, `BODY_SIZE` medium: the event-recorded summary or question when there is one, so rows that share a kind still scan apart (Mercury leads with the step name, not the status). It truncates to one line with the full text in a tooltip. When there is no recorded summary, line 1 is the kind label at `BODY_SIZE` medium, as before.
- Line 2, `META_SIZE`: the existing kind label ("Work completed", "Decision answered", "A failure was recorded", "Work is blocked", "Waiting for a response", "Outcome uncertain"), shown only when line 1 is the summary (when line 1 already is the kind label, skip this line). Failure uses `status_error` for a small leading mark; uncertain and blocked use `status_waiting`. The label text is `text` for failure, uncertain, blocked and waiting, and `text_muted` for completed and answered, so an exception is never quieter than a success. Colour is never the only cue. Completed and answered get no mark.
- Then, when present, a compact `META_SIZE` `text_muted` line labelled "Why" with the recorded reason. Do not infer a reason when the event has none. Show the recorded result or detail separately when present; rows grow to fit these lines.
- Reference line, `META_SIZE` `text_muted`: the references already shown ("Project activity", "Task activity", "Decision activity", "Run activity") joined with " · " instead of wrapped separate spans, one line, truncating. Evidence count, "{n} evidence items", on the same line, `text_faint`.
- Action: "Open decision" as a ghost small button at the right of line 1, only when a decision exists. It needs a tooltip only if it is icon only, it is not. Tab reaches it, Enter or Space activates it. Do not show a disabled link for a missing target, show nothing.
- A row must never call an uncertain or failed item successful, and the kind label alone carries that.

## States

| State | What shows |
|---|---|
| Loading | `loading_state` "Loading what happened while you were away…" under the interval line. Header and Done are real. |
| Loaded with rows | Rows, footer when more exist. |
| Empty, interval loaded | `empty_state` "Nothing to show from your time away." with no action. |
| No interval | "No time away recorded yet." same empty style. |
| Failed, nothing loaded | `error_state`: "Could not load what happened while you were away." with ghost small Retry, `status_error` text. |
| Failed after some rows | Keep the rows. One `error_state` row above the footer: "Some items could not be loaded." with Retry. Never show the failure as an empty list. |
| Load more in flight | The "Load more" button shows its loading state and is disabled, "{count} shown" does not change until the page arrives. |

Failure and empty lines use the same `error_state` and `empty_state` components as Inbox and Learned. They are not bare text.

## Keyboard and focus

Tab order: Done, then rows with an action in order, then Retry or Load more. Rows without an action are not tab stops. Up and Down move between actionable rows if the list pattern from the Inbox is reused, otherwise Tab only. Focus ring is the shared `keyboard_focus_ring`. On open, focus goes to Done so Escape or Enter closes at once. On Done, focus returns to the previous destination's last focus.

## Narrow and long data

At about 700 px: header title and Done stay on one line, the title may wrap onto two before Done wraps. Long reference text truncates. Summary and reason text wrap to at most two lines each. Fifty rows scroll inside the page, header stays put if the page uses the shared page scroll. The page is a single scroll area, not nested scrollers.

## Frames for QA (shared dev build, window-only, light and dark)

A1 With rows, including one failure, one uncertain and one decision with Open decision. A2 Loading. A3 Empty interval. A4 No interval. A5 Failed, nothing loaded, then Retry pressed. A6 Failed after rows ("Some items could not be loaded."). A7 Multi-page with "{count} shown" and Load more, then Load more in flight. A8 About 700 px wide with the long scope note and long references. A9 Keyboard: Done focused on open, Tab to Open decision, ring visible. Needs a controlled Away fixture, no live Runtime read.
