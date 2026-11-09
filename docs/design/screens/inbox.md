# Inbox

User job: "Answer what's blocking the team, fast." Product shape is in [ia.md](../ia.md) (Inbox row). This file is the build target for the Slice 11 Inbox fixes. Keep what already ships: the grouped list, choice rows, Retry that is safe, Snooze with Undo, and draft kept on every error. Proposed answers remain deferred.

## Layout

List on the left, detail on the right at wide widths. Below the compact breakpoint the detail replaces the list with a back control. Changing tab always leaves detail: below the compact breakpoint it closes the detail and shows that tab's list or its empty state, never a blank detail pane or a stale back control. Focus moves to the selected tab. At wide widths the selection clears and the detail pane shows its ready empty text. Header: "Inbox" title, unanswered count, Refresh as a ghost icon button on the right with tooltip "Refresh inbox".

## Tabs and hints

- Tabs (Waiting on you, Elsewhere, Answered) are real tabs: underline or filled selected state from `theme.rs`, count after the label, Left and Right switch.
- Keyboard hints are never styled like a tab or a button. "J / K" lives as a muted `META_SIZE` footer line under the list, or in the tooltip of the list, not in the tab row. Order is always J (down) then K (up) only if the footer says "J next, K previous". Plain words beat a glyph pair.

## List row

`min_h(INBOX_DECISION_ROW_HEIGHT)` (68 px, kept as a minimum so larger text sizes can grow it, accepted for accessibility). Status dot in a fixed 16 px slot, then two lines: question title (`BODY_SIZE`, one line, truncating) and subtitle at `META_SIZE` `text_muted`: project, "Waiting on you 3h" in words. Full-row hover, selected and focus fill from `Theme::list_row`. Group headers are small-caps muted with a count.

## Detail

Question, context and source, then the answer choice rows ("Choose an answer"), then the "Or answer yourself" editor (see I4) with the primary action at the right, Snooze H beside it. One primary button only. Draft and status stay on switching questions.

**Successful answer.** After the answer is recorded, keep the existing detail status "Answer recorded · not delivered yet". Do not show a second, option-specific receipt banner. Pre-answer approval confirmation and existing retry/draft behavior remain unchanged.

**Compact detail width.** When the detail replaces the list, its pane fills the full width and its content column is `CHAT_COLUMN_MAX_WIDTH` (720 px) at most, centred in the pane with `spacing::LG` side padding, as in the [Gumloop ask-input reference](../references/gumloop-agent-asks-input.jpg). The question, choices, editor and footer share that one column, so none of them hug the left edge of a wide pane. At wide widths the detail pane keeps the same rule inside its own pane.

**Answer stays with the question.** The primary action stays in the detail footer (I5), not inside the editor, and does not move. The footer is part of the same centred column: when the question, choices and editor are shorter than the pane, the footer sits directly under the editor (`spacing::LG` below it), so the answer and the button read as one group. Only when the content is taller than the pane does the footer pin to the bottom edge of the pane, with the content scrolling above it. It never floats at the bottom of a tall empty pane away from the choices.

**Stopped-run retry lookup.**
- Selecting a question checks whether it has an eligible stopped run. While the lookup is pending, show the muted, non-interactive line "Checking for a stopped run…" in the detail area where run-retry guidance appears.
- When lookup succeeds, show the existing retry guidance and "Retry run" action if an eligible run is found. If no eligible run is found and there is no previously created retry request, hide the retry section.
- When lookup fails, do not treat that as no stopped run. Show "Couldn't check for a stopped run." with a small "Check again" action that repeats only the eligibility lookup. Keep "Retry run" hidden if no retry request has already been created.
- A retry request retained after an uncertain submission is separate from lookup state. Keep its existing "Retry run" action, saved request, and submission-status copy available even if a later lookup fails or finds no link. The lookup failure still shows its copy and "Check again" action. Retrying still submits that exact request, and Runtime rejects a changed stop. Never rebuild or replace the saved request.
- Lookup status and recovery never submit an answer or change the answer draft or selected answer. Keep them separate from the answer editor and footer. Run-retry submission remains separate: it never answers the decision.

## Review links

Shipped: an Inbox question may include an optional list of review links after its context and before the answer choices. Each clickable, keyboard-accessible row shows the asker's label and the destination for an HTTP(S) URL, project-root file or Hull-managed artifact. Hide the section when there are no links. Do not fetch, preview or open anything on render.

Open only on explicit activation. Validate local files and artifacts against their authorized project root or artifact store at open time, including symlinks. Show a clear error for missing or out-of-scope targets. Show the external URL destination and confirm before opening it. Never execute a file as a side effect.

Decided 2026-11-04 (designer, owner-selected Finder reveal):
- **URL row:** shows the label and the host and path. Activating it shows a small confirm with the full destination ("Open example.com/x in your browser?", Open and Cancel). Only Open leaves the app.
- **File and artifact rows:** show the label and a short path (relative to the project root, or the artifact's file name). Activating reveals the item in Finder. It never opens or runs it. Hull artifacts show the file name only.
- **Never show hashes, ids or storage paths** on a row, tooltip or error. An artifact is identified by its label and file name.
- **Missing or out of scope:** a plain inline line under that row, "File not found." or "Outside this project.", muted, no dialog. The row stays and stays clickable only if it can still be revealed.
- **Hover, pointer and focus fill only on rows that can act.** A row that cannot act is plain text.
- **Refusal wording:** say what happened and nothing about internals, for example "Could not open this link."

Links remain with the question across restart and do not change its answer, draft or continuation flow.

## States

- **Loading.** Skeleton rows, header and tabs real. "Loading questions…" only as the accessible label.
- **Empty.** Shipped and correct, keep. Per tab a title and one line: "Nothing waiting on you" with "Questions routed to you will appear here.", "Nothing in progress elsewhere" with "Questions your teammates are handling will appear here.", "No answered decisions yet" with "Completed decisions will appear here." Shared empty state with the Inbox icon.
- **Error.** "Could not load Inbox" with ghost small Retry in place of the list. A failed refresh keeps the loaded rows and shows "Could not refresh Inbox. Showing your last loaded items." as one muted line under the header. "Inbox connection stopped" uses the same Retry.
- **More questions.** When the Runtime reports a next page, a ghost small "Load more" button sits below the scrolling list, not inside it. A failed page load uses the refresh error above and keeps the loaded rows. The list scrolls on its own, the header and tabs stay put.
- **Disconnected, busy, out of date.** Existing copy stays. Draft is kept and says so.

## Keyboard

J and K move, Enter opens or accepts, Cmd-Return answers, X rejects, R retries, H snoozes, Esc returns from detail to list, Tab order is list, then detail top to bottom.

## Evidence

Window-only light and dark frames from the shared dev build: populated with both tabs, empty, loading, load error, refresh error, and one focused row. Stills cannot prove hover or motion.

Code: `crates/app/src/decisions_view.rs`, `decisions_view/`.

## Polish fixes I1 to I5, exact values (for ui-impl-2)

Source read at origin/main: `decisions_view/detail.rs` (`render_decision_row`, `render_answer_choices`, `render_answer_footer`), `decisions_view/presentation.rs` (`render_tabs`), tokens in `theme.rs`. No new tokens needed except one, named below. Existing words only.

**I1. Move the key hint out of the tab row.** Today `render_tabs` appends `hints.join(" · ")` ("J/K move · H snooze") at `LABEL_SIZE` after the last tab, so it reads as a fourth tab.
- Delete the hint child from `render_tabs`. Tabs end with the tab strip, right side empty (Refresh stays in the header).
- Put the same string in the footer, left of Snooze, `META_SIZE`, `text_muted`, `truncate`, only when the detail footer is visible. In the compact (list only) layout, show it as the tooltip of the list, not as text.
- Tab strip gets `gap_1` as now, nothing else changes.

**I2. Age on the right, dim answered rows.** `DecisionRequest.created_at` exists (`core/workflows/decision.rs:13`) and `relative_age` exists (`format.rs:8`, used by `project_home_age.rs`).
- Row layout: top line is a flex row, question `flex_1 min_w_0` and the age `flex_shrink_0 ml(spacing::SM)`, `META_SIZE`, `text_faint`, text `relative_age(now - created_at)` with no prefix, same as Project Home.
- Question line: `BODY_SIZE`, `truncate` (one line), full question as the row tooltip and the accessibility label (already set).
- Subtitle line unchanged (`requester · summary`, `META_SIZE`, `text_muted`, `truncate`).
- Answered tab rows: question and subtitle `text_muted`, age `text_faint`, so answered reads quieter than waiting.

**I3. One consistent row height (68 px minimum).** Today `min_h(INBOX_DECISION_ROW_HEIGHT)` (68) is the row floor.
- Every row is at least 68 px and always 2 lines (question, subtitle), as `min_h(INBOX_DECISION_ROW_HEIGHT)`. Decision: keep `min_h`, not an exact `h`, so larger accessible text is never clipped. Keep the token at 68.
- Vertical padding `py_2` (8) so two lines (BODY 13 plus META 12 at about 18 and 16 line heights) sit centred in 68. Selected and unselected rows have the same height. Do not add an outline on select.

**I4. Detail leads with the question.** In `render_selected_detail` and `render_answer_choices`:
- Order: question (`TITLE_SIZE`, semibold), meta line (`META_SIZE`, `text_muted`), then the answers, then "Or answer yourself".
- Section labels "CHOOSE AN ANSWER", "OR ANSWER YOURSELF": stop using all caps. Use sentence case "Choose an answer", "Or answer yourself", `META_SIZE`, semibold, `text_muted`, `mt(spacing::LG)` above and `mb(spacing::XS)` below. Existing words, only the case changes.
- Choice rows keep `min_h(CONTROL_HEIGHT)`, full width HullRow, 1/2 shortcut chips as now.
- **Single-choice indicator.** Each choice row starts with a 16 px radio circle in a fixed 16 px slot: 1 px `border` ring when unselected, `accent` ring with a filled `accent` centre dot when selected, `spacing::SM` before the label. The shortcut chip stays at the right. Selection is one at a time, and exactly one source is submitted. Explicitly picking a choice (click, Space or a digit) makes that choice the sole source and keeps any unsent custom draft in the editor, unchanged and not submitted. Editing the editor text switches the source to custom and clears the choice. Focus alone, in either place, never changes the source. An empty custom editor with no choice leaves Answer disabled. The selected row also takes the normal selected fill.
- **Option boundaries.** Each choice is its own row with a 1 px `border` hairline between rows, in one bordered `raised` group with `SURFACE_RADIUS`, no hairline after the last row. Do not add per-row cards, gaps or shadows. The group matches the other list groups in the app.
- **Accessibility.** The row is one radio in a group: accessible name is the choice label, state is checked or not, and the group is named "Choose an answer". Left and Right are not used. Up and Down move focus between choices, Space and click select, and the digit keys select directly. Enter on an unselected choice does not select it (see No default answer). Focus uses the normal row focus ring, so focus and selection stay distinct.

**I5. Disabled primary recedes.** In `render_answer_footer`:
- When `can_answer` is false the label is "Answer" (no "Choose an answer · ⌘↵", the section above already says it) and the button is the kit `disabled` primary. The shortcut goes in the tooltip: "Answer · ⌘↵" and, when disabled, "Choose an answer first".
- When enabled the label stays "Answer · ⌘↵".
- Snooze stays `Snooze · H` ghost small. The footer hint from I1 sits between them on the left, so layout is hint left, Snooze, Answer right. Footer height unchanged (`py_2`).

Check list for the PR frames: wide dark and light with 7 rows, one selected, one Answered tab frame, one narrow frame. Rows must be the same height in all of them.

## No default answer (product call, product-partner, 6 Nov 2026)

An open question never starts with a choice selected, and never with the Answer button enabled.
- **Nothing selected on open.** No row has a check or a selected fill until the user picks one (click, Space or the digit key) or types in "Or answer yourself". The Answer button is disabled until then.
- **Recommendation.** If the agent recommends an option, mark that row with a muted "Recommended" label and a one-line reason under it, and leave it unselected.
- **Enter on an unselected row** does nothing visible except a muted hint line "Choose an answer". It never submits.
- **Exception.** A pure acknowledgement with one possible action (for example "Got it") may show that action as the focused primary button. It still needs an explicit click or Enter.
- This applies to every choice, not only ones that approve, spend or change something, so the rule is one rule, not a judgement per question.
- Frames: open question with nothing selected and Answer disabled, a recommended option unselected, light and dark.

## Long text and typing (Slice 06 regrade)

- **Long question.** The detail title wraps to as many lines as it needs, never truncates, and the detail scrolls as one column with the footer pinned. The list row keeps one truncated line with the full question as its tooltip.
- **Long choice label.** A choice label wraps inside its row and the row grows. The radio circle and shortcut chip stay top aligned in their slots.
- **Digit keys.** 1 and 2 select a choice only when focus is on the list or a choice row. With focus in the "Or answer yourself" editor, a digit is typed text and never selects.
- **Editing.** Typing in the editor switches the source to custom and clears the choice. Clearing the editor with no choice disables Answer again. Esc in the editor returns focus to the choices and keeps the draft.
- **Frames.** Light and dark: a very long question with long choices, a digit typed in the editor with a choice selected, and an edited draft with the choice cleared.
