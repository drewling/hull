# Inbox
Job: "Answer what's blocking the team, fast." The one decision inbox: grouped questions on the left, the open question on the right (see [ia.md](../ia.md)).
Primary action: Answer (Cmd-Return), one primary button, disabled until an answer exists.

## Layout
```text
Inbox   3 unanswered
[Needs you 3] [Answered 12]
GROUP  count          | Question (wraps, never cut)
o Question title  3h  | meta line, context, source
  project · Waiting.. | Review links (optional)
  ...  (rows 68 min)  | Choose an answer: radio rows
  Hull is handling 1  | Or add your own: Your answer…
                      |                        [Answer]
```
Below the compact breakpoint the detail replaces the list with a back control; content is a centred column (720 max) holding question, choices, editor and footer, with the footer directly under the editor unless content is taller than the pane. Filter tabs use a bordered segmented control; waiting questions and answer choices use separate rounded surfaces. The Dictate control sits inside the custom-answer field; Answer stays in the footer. Changing tab always leaves detail and moves focus to the tab. Navigation, choice and Retry shortcuts appear in tooltips on their rows and controls, not in the footer.

## States
| State | What shows |
|---|---|
| Loading | Skeleton rows; header and tabs real. |
| Empty | Per tab, with the Inbox icon: "Nothing waiting on you" / "Questions for you will appear here."; "No answered decisions yet" / "Completed decisions will appear here." |
| Error | With no rows, show “Couldn’t refresh the Inbox.” with Retry; a stopped executor says “Hull is disconnected. Reconnect to continue.” |
| Refresh failed | Keep loaded rows; line under the header “Couldn’t refresh the Inbox. Showing your last loaded items.” with a filled Retry button. |
| More questions | Ghost "Load more" below the list; a failed page uses the refresh error. The list scrolls alone. |
| Row | Question (one line, full text in tooltip), age on the right (faint), subtitle "requester · summary", or "Hull is handling this" on handling rows. No status dot on idle or waiting rows; a status dot is reserved for running work (alpha audit rule). Same height for all rows; Answered rows quieter. |
| Handling | Waiting ends with collapsed "Hull is handling N" when N is nonzero. Expand to read-only questions; selecting one shows its detail and choices without Answer. The Inbox badge counts only questions waiting on the user. |
| Nothing chosen | No default answer: no row selected and Answer disabled until click, Enter or Space on a focused choice, digit, or typing. Cmd-Return without an answer shows "Choose an answer". Disabled label "Answer". |
| Recommended | Agent-recommended row is marked "Recommended" with a one-line reason, still unselected. A pure acknowledgement ("Got it") may be the focused primary but needs a click or Enter. |
| Answer source | One source is submitted. Picking a choice keeps an unsent custom draft untouched; typing in the editor clears the choice; empty editor and no choice disables Answer. Draft survives errors and switching questions. Focus alone never changes the source. A definite send failure shows “Couldn’t send answer.”; an unknown outcome shows “Couldn’t confirm your answer was saved.” Both offer an explicit Retry and keep the selected choice or draft. Retry reuses the same command; no answer or message is replayed automatically, and a visibly delivered answer is not resent. While an answer command is pending or its outcome is unknown, keep the matching choice and draft visible with read-only inputs; dim choices and dictation and use a surface-filled editor with full-color draft text. Initial submit shows muted “Saving your answer…” and disabled Answer. Explicit retry keeps the uncertainty message, shows the branded spinner with “Retrying…” and disables Retry. A definitive rejection clears the pending command so the answer can be edited after refresh.
| Read retry | Retry reads Inbox data only and never repeats a pending answer or other write. |
| Long content | Question wraps in detail; choice labels wrap and the row grows; the radio stays top aligned. |
| Review links | Optional rows after the context: label plus destination. Nothing fetched or opened on render. URL asks "Open example.com/x in your browser?" (Open, Cancel). Files and artifacts reveal in Finder, checked against the project root or artifact store at open time, never run, symlinks rejected, no hashes or ids shown. Links stay with the question across restart. Problems show a muted line "File not found." or "Outside this project."; refusals say "Could not open this link." Rows that cannot act are plain text. |

## Keys
J and K move, Enter opens or accepts, Cmd-Return answers, X rejects, R retries a failed answer, Esc goes detail to list with row focus, Left and Right switch tabs. Choices are one radio group: Up and Down move, Enter, Space or click selects, digits 1 and 2 select only when focus is not in the editor. Esc in the editor returns to the choices and keeps the draft.
Reference: [ClickUp agent asks](../references/mobbin/05-clickup-agent-asks.webp)
