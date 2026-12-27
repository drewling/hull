# Inbox
Job: "Answer what's blocking the team, fast." The one decision inbox: grouped questions on the left, the open question on the right (see [ia.md](../ia.md)).
Primary action: Answer (Cmd-Return), one primary button, disabled until an answer exists.

## Layout
```text
Inbox   3 unanswered
[Needs you 3] [Answered 12]
GROUP  count          | Question (wraps, never cut)
o Question title  3h  | meta line, context, source
  project · Waiting…  | Context and answer choices
  ...  (rows 68 min)  | Radio rows
  Hull is handling 1  | Your answer…
                      |                        [Answer]
```
Below the compact breakpoint the detail replaces the list with a back control; content is a centred column (720 max) holding question, choices, editor and footer, with the footer directly under the editor unless content is taller than the pane. Filter tabs use a bordered segmented control; the list is the shared [question row](../ia.md#shared-patterns) and answer choices use separate rounded surfaces. The Inbox list is a full-height pane: its title starts 16pt down, or 16pt below the title strip when the strip holds window controls over it (collapsed or narrow sidebar). The 28-point [Dictate](../previews/inbox-answer-dictate.png) and [Stop](../previews/inbox-answer-recording.png) controls sit 8 points from both the right and bottom edges of the custom answer field. Answer stays in the footer. Changing tab always leaves detail and moves focus to the tab. Navigation, choice and Retry shortcuts appear in tooltips on their rows and controls, not in the footer.

A finished question shows one outcome panel under it, the Answered frame's: the answer as given, or "Question withdrawn" with the reason. There is no history list, and no separate "cancelled" line.

## States
| State | What shows |
|---|---|
| Loading | Skeleton rows; header and tabs real. |
| Empty | Per tab, with the Inbox icon: "Nothing waiting on you" / "Questions for you will appear here."; "No answered decisions yet" / "Completed decisions will appear here." |
| Error | With no rows, show “Couldn’t refresh the Inbox.” with Retry; a stopped executor says “Hull is disconnected. Reconnect to continue.” |
| Refresh failed | Keep loaded rows; line under the header “Couldn’t refresh the Inbox. Showing your last loaded items.” with a filled Retry button. |
| More questions | Ghost "Load more" below the list; a failed page uses the refresh error. The list scrolls alone. |
| Row | The shared question row: question up to two lines with an ellipsis (full text in the tooltip), then "{seat} · {project}" or "Hull is handling this", age on the right. No status dot. Answered rows are the same row with muted question text. |
| Handling | Waiting ends with collapsed "Hull is handling N" when N is nonzero. Expand to read-only questions; selecting one shows its detail and choices without Answer. The Inbox badge counts only questions waiting on the user. |
| Nothing chosen | No default answer: no row selected and Answer disabled until click, Enter or Space on a focused choice, digit, or typing. A question with no choices shows only the existing answer editor; it still needs typed text before Answer enables. Cmd-Return without an answer shows "Choose an answer". Disabled label "Answer". |
| Recommended | Agent-recommended row is marked "Recommended" with a one-line reason, still unselected. A pure acknowledgement ("Got it") may be the focused primary but needs a click or Enter. |
| Answer source | One source is submitted. Picking a choice keeps an unsent custom draft untouched; typing in the editor clears the choice; empty editor and no choice disables Answer. Draft survives errors and switching questions. Focus alone never changes the source. An ordinary or unknown send failure shows one “Couldn’t send answer.” with explicit Retry and a retained draft. Retry reads the current decision first; it does not resend when already Answered, and reuses the same command only when the original question is still Open and unchanged. No answer or message is replayed automatically. While a command is in progress, keep its choice and draft visible with read-only inputs, dim choices and dictation, and use the branded inline spinner with disabled actions. A definitive rejection clears the pending command so the answer can be reviewed after refresh.
| Dictating | The words heard so far show inside the answer editor where typed text goes, at the cursor, in muted italic with the newest visible, as in the composer; the field keeps its height. |
| Answered | One toast, "Answer sent to <requester>", confirms the answer. The page does not move. A question answered inside a chat shows "Answered: <choice>" in place instead. |
| Answered question | Seat and project (once when they are the same), the question, then "You answered {age}" (or "Answered for you while you were away {age}") with the full answer in the user's own words. The blocked-work summary and evidence are left out. Links are listed by what they are under "Links", then "Open {seat}'s chat". |
| Continuation stopped | In the existing question detail, explain when the answered work was cancelled, interrupted or could not reach its seat. Refresh the explanation with the current state. See the Inbox frames. |
| Read retry | Retry on an Inbox refresh error reads Inbox data only and never repeats a pending answer or other write. Answer Retry has the separate current-decision check above. |
| Learned correction | Keep the correction draft in place when Learned is paused, the profile read fails, or its revision changes. A nearby Retry refreshes only the learning state; it never records the correction. |
| Long content | Question wraps in detail; choice labels wrap and the row grows; the radio stays top aligned. |

## Keys
J and K move, Enter opens or accepts, Cmd-Return answers, X rejects, R retries a failed answer, Esc goes detail to list with row focus, Left and Right switch tabs. When choices exist they are one radio group: Up and Down move, Enter, Space or click selects, digits 1 and 2 select only when focus is not in the editor. Esc in the editor returns to the choices and keeps the draft.
Reference: [ClickUp agent asks](../references/mobbin/05-clickup-agent-asks.webp)

### Question copy

Ask the decision in one short sentence first. Use a second paragraph for consequences that change the choice. Name choices by their outcome, without numbers or repeated introductions. Keep short questions in the heading style. Render long or multi-paragraph questions at body size in both Inbox and inline answers. Keep every consequence and reference readable before the person answers.

The choice rows and custom field stand on their own. For an open non-urgent question without blockers, keep the impact in the impact line and put Set aside as a Default button beside the primary Answer in the footer. After setting aside, that same footer action reads Restore. Set aside keeps the draft and moves the question under Show set aside; Restore returns it to the active list. Neither action answers, cancels or wakes a seat. Counts still describe all unanswered questions.
