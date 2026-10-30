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
