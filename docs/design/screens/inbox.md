# Inbox

User job: "Answer what's blocking the team, fast." Product shape is in [ia.md](../ia.md) (Inbox row). This file is the build target for the Slice 11 Inbox fixes. Keep what already ships: the grouped list, the suggestion block, choice rows, Retry that is safe, Snooze with Undo, draft kept on every error.

References: Linear Inbox (list left, detail right, J and K, snooze), Zed notification list (muted meta under a title). Learn only from Zed.

## Layout

List on the left, detail on the right at wide widths. Below the compact breakpoint the detail replaces the list with a back control. Header: "Inbox" title, unanswered count, Refresh as a ghost icon button on the right with tooltip "Refresh inbox".

## Tabs and hints

- Tabs (Waiting on you, Elsewhere, Answered) are real tabs: underline or filled selected state from `theme.rs`, count after the label, Left and Right switch.
- Keyboard hints are never styled like a tab or a button. "J / K" lives as a muted `META_SIZE` footer line under the list, or in the tooltip of the list, not in the tab row. Order is always J (down) then K (up) only if the footer says "J next, K previous". Plain words beat a glyph pair.

## List row

36 px minimum, grows with wrapped question text. Status dot in a fixed 16 px slot, then two lines: who asks and the question title (`BODY_SIZE`, truncating to two lines), then meta at `META_SIZE` `text_muted`: project, "Waiting on you 3h" in words. Full-row hover, selected and focus fill from `Theme::list_row`. Group headers are small-caps muted with a count.

## Detail

Question, context and source, Hull's suggestion block (label HULL'S SUGGESTION, proposal, Accept suggestion Enter, Reject X), then CHOOSE AN ANSWER choice rows, then OR ANSWER YOURSELF editor with the primary action at the right, Snooze H beside it. One primary button only. Draft and status stay on switching questions.

## Review links

Planned Slice 05 follow-on, not a shipped capability: an Inbox question may include optional review links alongside who asked, why and what is waiting. The asking seat supplies durable project-root files or Hull-managed artifacts, or HTTP(S) URLs; no scratch worktree paths, arbitrary local paths or other URL schemes. Render each as a named, keyboard-accessible link with its type and destination visible, without fetching or opening it automatically. On activation, validate local targets against the authorized project root or artifact store at open time, including symlinks, and show a clear unavailable error if missing or out of scope. Before opening an external URL, show its destination and ask for confirmation; never execute files as a side effect. Keep the existing answer, draft and continuation flow unchanged. File preview is later. Acceptance: a seat asks for review with one durable file and one URL, the user sees the context and links in the same Inbox question, opens each explicitly with the appropriate checks, then answers and the existing continuation resumes. Restart retains the links. No preview or automatic navigation is implied.

**Link copy:** Type labels are “Project file”, “Artifact” and “Website”. Show the actual destination, not just the name. For an external URL, confirm with “Open website?”, the full destination, and buttons “Cancel” and “Open website”. If a safe local opener is unavailable, disable affected file links and explain “Opening files is not available yet.” Use “This file is unavailable.” for a missing file, “This file is outside the project or artifact store.” for an out-of-scope file, and “Could not open this link. Try again.” for an attempted open that fails. Do not claim a missing file when the cause is unknown. Local opening remains conditional on a verified safe opener; this copy does not authorize an unsafe fallback.

## States

- **Loading.** Skeleton rows, header and tabs real. "Loading questions…" only as the accessible label.
- **Empty.** Shipped and correct, keep. Per tab a title and one line: "Nothing waiting on you" with "Questions routed to you will appear here.", "Nothing in progress elsewhere" with "Questions your teammates are handling will appear here.", "No answered decisions yet" with "Completed decisions will appear here." Shared empty state with the Inbox icon.
- **Error.** "Could not load Inbox" with ghost small Retry in place of the list. A failed refresh keeps the loaded rows and shows "Could not refresh Inbox. Showing your last loaded items." as one muted line under the header.
- **Disconnected, busy, out of date.** Existing copy stays. Draft is kept and says so.

## Keyboard

J and K move, Enter opens or accepts, Cmd-Return answers, X rejects, R retries, H snoozes, Esc returns from detail to list, Tab order is list, then detail top to bottom.

## Evidence

Window-only light and dark frames at the exact head: populated with both tabs, empty, loading, load error, refresh error, and one focused row. Stills cannot prove hover or motion.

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

**I3. One fixed row height.** Today `min_h(INBOX_DECISION_ROW_HEIGHT)` (68) and the Suggested pill adds a third line, so rows grow.
- Make the height exact: `.h(px(INBOX_DECISION_ROW_HEIGHT))` for every row, 2 lines (question, subtitle). Keep the token at 68.
- Move the "✦ Suggested" pill onto the subtitle line, right aligned, `flex_shrink_0`: subtitle is `flex_1 min_w_0 truncate`, pill after it with `ml(spacing::SM)`. Pill unchanged (`px_1`, `CONTROL_RADIUS`, 1 px `accent` border, `LABEL_SIZE`, `accent` text).
- Vertical padding `py_2` (8) so two lines (BODY 13 plus META 12 at about 18 and 16 line heights) sit centred in 68. Selected and unselected rows have the same height. Do not add an outline on select.
- The faint status line used in other proposal states (`text_faint`, `LABEL_SIZE`) also goes on the subtitle line, never a third line.

**I4. Detail leads with the question.** In `render_selected_detail` and `render_answer_choices`:
- Order: question (`TITLE_SIZE`, semibold), meta line (`META_SIZE`, `text_muted`), then the answers, then the Hull suggestion card, then "Or answer yourself". Today the suggestion card comes first.
- Section labels "HULL'S SUGGESTION", "CHOOSE AN ANSWER", "OR ANSWER YOURSELF": stop using all caps. Use sentence case "Hull's suggestion", "Choose an answer", "Or answer yourself", `META_SIZE`, semibold, `text_muted`, `mt(spacing::LG)` above and `mb(spacing::XS)` below. Existing words, only the case changes.
- Suggestion card: keep, `SURFACE_RADIUS`, 1 px `border`, `bg(theme.surface)`, `p_3`. Its own sub-labels ("Suggested by Hull", "Past choices behind this suggestion") use `META_SIZE`, not `LABEL_SIZE`, so nothing below 12 px except the pill.
- Choice rows keep `min_h(CONTROL_HEIGHT)`, full width HullRow, 1/2 shortcut chips as now.

**I5. Disabled primary recedes.** In `render_answer_footer`:
- When `can_answer` is false the label is "Answer" (no "Choose an answer · ⌘↵", the section above already says it) and the button is the kit `disabled` primary. The shortcut goes in the tooltip: "Answer · ⌘↵" and, when disabled, "Choose an answer first".
- When enabled the label stays "Answer · ⌘↵".
- Snooze stays `Snooze · H` ghost small. The footer hint from I1 sits between them on the left, so layout is hint left, Snooze, Answer right. Footer height unchanged (`py_2`).

Check list for the PR frames: wide dark and light with 7 rows including 2 Suggested, one selected, one Answered tab frame, one narrow frame. Rows must be the same height in all of them.
