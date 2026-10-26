# Seat view

User job: "Watch a seat, take over, hand back." The seat view is one chat with the seat, like the OpenCode desktop chat or Claude Code. The chat is the agent: there are no Transcript or Terminal tabs and no separate terminal view (Tayo, 2026-10-26). Reference: Zed's agent panel thread, cropped from the review poster on zed.dev/agentic and annotated ([seat-view-zed.webp](../ia/seat-view-zed.webp)). Graded against main 8397d4a. [seat-view-before.webp](../ia/seat-view-before.webp) puts that screen beside Zed, and its numbered marks match the list below.

## What is wrong today

The numbers match the marks on the comparison crop.

1. The header is a title and one grey line. Status is a word inside that line, and nothing shows the control state.
2. The work plan is a wall of text. Each step has a "Done", "Next" or "Blocked" label above it and no state icon. It is open by default and pushes the chat below the fold.
3. "Refresh" is a full-size bordered button beside the plan, the loudest control on the screen, for the least important action.
4. Transcript and Terminal tabs split one conversation into two views, with a double rule and an empty band under them.
5. The transcript is pinned left at 720 px, leaving a dead gutter on the right at 1280 wide.
6. You and Assistant look the same: a grey label above plain text, with a rule under every message.
7. Take control sits in a 40 px footer, as far as possible from the header that names what it controls, and there is nowhere to type to the seat.
8. Seat rows in the sidebar are uneven: the selected one is two lines, the rest one.

## Layout, top to bottom

1. **Screen header** (shared pattern). Row 1: task title at `TITLE_SIZE`, semibold, truncated. On the right, the status chip, then Hand back while you have control, then a `...` overflow button. Row 2, in `META_SIZE` muted: role, project, model and cost, joined with " · ". Leave out unknown values. Never show $0 for an unknown cost. One rule under the header.
2. **Plan strip**, collapsed by default to one 32 px row: a state icon, "Plan", "2 of 4", then the current step (or the blocked one) truncated. Expanding shows plan items (shared pattern), up to `TODO_PLAN_SCROLL_MAX_HEIGHT`. Refresh becomes an icon-only ghost button with a tooltip, shown only after a load fails. Hide the strip when the seat has no saved plan.
3. **Chat.** Centred column, max 720 px, 24 px side padding, so the gutter splits evenly on both sides. Message blocks (shared pattern), with no rules between them and `spacing::LG` between turns. Commands the seat runs and their output are tool rows in the chat, collapsed to one line and expanded on click (mono, scrolls inside the row past 12 lines). "Follow latest" floats above the composer only when scrolled up.
4. **Composer**, pinned to the bottom of the chat column, same width. Reuse `ComposerPill` (the New work composer) with the seat fixed, so there is one composer in the app. Placeholder while observing: "Message Builder". Enter sends, Shift-Enter adds a line.

There is no footer and no tab bar.

## Taking control by typing

Typing in the composer is taking control. The first keystroke in an empty composer requests control, so the typing guard is on before you send anything: automatic deliveries and Inbox answers to this seat queue instead of landing in the chat. A one-line notice above the composer says "Automatic messages wait while you have control" and shows the count when any are waiting ("2 messages waiting").

| Control state | Chip | Header button | Composer |
|---|---|---|---|
| Observing | Running, Waiting, Blocked, Failed or Dormant (seat status) | None | Enabled. Typing takes control. |
| Taking control | "Taking control" with a spinner | None | Keeps your text. Send waits until control is granted. |
| You have control | "You have control" (accent) | Hand back (primary, ⌘⇧T) | Enabled. Your messages go straight to the seat. |
| Handing back | "Handing back" with a spinner | Disabled "Hand back" | Disabled with "Handing back" |
| Blocked | "Control protected" (waiting colour) | Retry | Keeps your text. Send disabled, reason in the tooltip. |

Hand back never sends the waiting messages on its own ([domain.md](../../architecture/domain.md), human takeover). After hand back, the notice lists them, and each one has Send or Discard. ⌘⇧T also takes control without typing (focuses the composer). The overflow menu is keyboard operable and includes only actions implemented for the selected seat; currently Copy seat id is the supported action.

Labels are one or two words. Sentences go in the chip tooltip or the notice line, never on a button. Unattended turn limits are not in the app (Tayo, 2026-10-26). They are CLI only.

## Type scale

| Use | Token | Weight | Colour |
|---|---|---|---|
| Task title | `TITLE_SIZE` 15 | Semibold | `text` |
| Meta line, chip, buttons, notice | `META_SIZE` 12 | Regular | `text_muted` |
| Plan items, message body, composer | `BODY_SIZE` 13 | Regular | `text`, done items `text_muted` |
| Role label on tool and system rows | `LABEL_SIZE` 11 | Medium | `text_faint` |
| Code, paths, command output | Mono 12 | Regular | `text` |

No raw `px(11.)`, `px(12.)` or `px(16.)` in the view. Spacing uses `spacing::*` only.

## States

- **Loading:** the header is real, with three skeleton message blocks and the composer. Never an empty pane.
- **No run yet:** "No messages yet" centred in the column, with the composer ready. Sending starts the seat.
- **Chat error:** an inline line in the column with Retry. The header and composer stay.
- **Plan error:** the strip row says "Couldn't load the plan", with the Refresh icon button.
- **900 wide:** the column and composer fill the width with 16 px padding. The overflow menu stays and the meta line truncates from the end.
- **Light and dark:** all colours come from `Theme`. Check both before opening the PR.

## Keyboard

Opening a seat focuses the composer. ⌘⇧T takes control or hands back. Tab order: Hand back (when shown), overflow, plan strip, chat, composer. Escape in the composer moves focus to the chat, where J and K move between messages and Escape again returns to the sidebar. The overflow menu opens with Enter or Space and closes with Escape, returning focus to its button.
