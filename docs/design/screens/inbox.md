# Inbox

User job: "Answer what's blocking the team, fast." Product shape is in [ia.md](../ia.md) (Inbox row). This file is the build target for the Slice 11 Inbox fixes. Keep what already ships: the grouped list, the suggestion block, choice rows, Retry that is safe, Snooze with Undo, draft kept on every error.

References: Linear Inbox (list left, detail right, J and K, snooze), Zed notification list (muted meta under a title). Learn only from Zed.

## Layout

List on the left, detail on the right at wide widths. Below the compact breakpoint the detail replaces the list with a back control. Header: "Inbox" title, unanswered count, Refresh as a ghost icon button on the right with tooltip "Refresh inbox".

## Tabs and hints

- Tabs (Waiting on you, Elsewhere, Answered) are real tabs: underline or filled selected state from `theme.rs`, count after the label, Left and Right switch.
- Keyboard hints are never styled like a tab or a button. "J / K" lives as a muted `META_SIZE` footer line under the list, or in the tooltip of the list, not in the tab row. Order is always J (down) then K (up) only if the footer says "J next, K previous". Plain words beat a glyph pair.

## List row

`min_h(INBOX_DECISION_ROW_HEIGHT)` (68 px, kept as a minimum so larger text sizes can grow it, accepted for accessibility). Status dot in a fixed 16 px slot, then two lines: question title (`BODY_SIZE`, one line, truncating) and subtitle at `META_SIZE` `text_muted`: project, "Waiting on you 3h" in words. Full-row hover, selected and focus fill from `Theme::list_row`. Group headers are small-caps muted with a count.

## Detail

Question, context and source, then the answer choice rows ("Choose an answer"), then Hull's suggestion block (Accept suggestion Enter, Reject X), then the "Or answer yourself" editor (see I4) with the primary action at the right, Snooze H beside it. One primary button only. Draft and status stay on switching questions.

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

**I3. One consistent row height (68 px minimum).** Today `min_h(INBOX_DECISION_ROW_HEIGHT)` (68) and the Suggested pill adds a third line, so rows grow.
- Every row is at least 68 px and always 2 lines (question, subtitle), as `min_h(INBOX_DECISION_ROW_HEIGHT)`. Decision: keep `min_h`, not an exact `h`, so larger accessible text is never clipped. Keep the token at 68.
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

## Review links on a question (UI spec, planned)

Contract: `decision-runtime.md` "Review links on questions". Kinds are `url`, `project_file` and `artifact`. Nothing is fetched, previewed or opened on render. The answer flow is unchanged.

**Placement.** In the detail, after the meta line and before "Choose an answer", a section "Review before answering" (sentence case, `META_SIZE`, semibold, `text_muted`, same spacing as the other section labels). Hidden when the question has no links. Hull evidence (`artifact`) rows share this list, in the order given.

**Link row.** Full-width HullRow, `CONTROL_HEIGHT` tall, two parts:
- Left: 14 px type icon in `text_muted` (globe for url, file for project_file, the existing artifact icon for artifact), then the label (`BODY_SIZE`, `text`, one line, truncate).
- Right: destination, `META_SIZE`, `text_faint`, truncate from the start (`min_w_0`). Url shows the host only, project_file shows the project-relative path, artifact shows its short id. Url also gets a 12 px external-arrow icon after the host so it reads as leaving Hull.
- The label is plain text from the asker. Never render it as a link or as markup, and never colour it as a link. The destination is the trusted part, so it is always visible and the label never replaces it.
- Hover, selected, pressed and focus use the shared HullRow states. Tooltip is the full destination: full URL, full relative path, or artifact id. Accessibility label "Open {label}, {destination}".
- Cap at 5 rows. More shows a ghost row "Show {n} more" that expands in place.

**Keyboard.** Rows are in the Tab order after the meta line and before the answer choices. Up and Down move between link rows, Enter or Space opens the confirm (url) or the opener (others). Esc in the confirm returns focus to the row. The existing 1 and 2 answer shortcuts and Cmd-Enter stay global and are not captured by link rows.

**Confirm step (url only).** A small modal over the Inbox, `SURFACE_RADIUS`, 420 px wide, focus starts on "Open in browser" only when the host is plain ASCII, otherwise on Cancel.
- Title: "Open this link?" (final).
- Body: label on one line, `text_muted`. Under it a bordered block with "Host" and the full host in `BODY_SIZE` monospace, then "Address" and the full URL wrapped, never truncated, `META_SIZE`.
- Internationalised host: show both lines, "Host" (Unicode form) and "Punycode" (xn-- form), and a one-line warning in `status_waiting`: "This address uses international characters. Check both forms." (final, product-partner).
- Buttons right aligned: ghost "Cancel", primary "Open in browser". Confirmation is not remembered, so there is no "don't ask again".
- Opening closes the modal and returns focus to the row. The question stays open and unanswered.

**project_file.** Opens through the contract's safe opener, which exists only for allowlisted document types. When no safe opener is available the row is disabled: text and icon `text_faint`, no hover, tooltip "Opening this file is not available yet." followed by the relative path. Keep it in the tab order (focusable, not activatable) so a keyboard user hears the reason. The path is still shown so the user can find it.

**artifact.** Opens the existing evidence view. If the integrity check fails at open, the row shows the unavailable state below.

**Unavailable (any kind).** After a failed recheck (access lost, file changed, artifact integrity failed): the row stays, the destination text is replaced by "Unavailable" in `text_faint`, tooltip gives the safe reason ("The file changed after this question was asked."). Never remove the row silently and never block answering.

**Not in this increment.** Inline preview, remembered confirmations, link editing, and more than the three kinds.

**Evidence.** Spec only, no crop. Linear and Zeron have no link or attachment row I could capture from official public pages, and a mock of a mock is not acceptable, so I am not producing a SIMULATED crop unless asked. The row reuses the Inbox choice row proportions already in this file.

Final copy (product-partner ruling): section "Review before answering". Type labels "Project file", "Artifact", "Website" (used in the accessibility label and tooltip, e.g. "Website, example.com"). Dialog "Open this link?", "Host", "Address", "Punycode", "Cancel", "Open in browser". International host warning "This address uses international characters. Check both forms." Disabled local file "Opening this file is not available yet." Missing or integrity failure "Unavailable". Failed open "Could not open this link. Try again." shown as a `status_error` META line inside the dialog (url) or under the row (others), the question stays answerable. Expansion "Show {n} more". The full destination stays in the accessible label, and the confirm always shows the full URL, never the label alone. The safe file opener stays conditional on researcher verification, with no unsafe fallback, so the disabled state is the default until it lands.
