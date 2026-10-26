# Seat view

User job: "Watch a seat, take over, hand back." Reference: Zed's agent panel thread ([seat-view-zed.webp](../ia/seat-view-zed.webp), from zed.dev/agentic). Graded against main 8397d4a. The annotated comparison is attached to the PR that added this page.

## What is wrong today

The numbers match the marks on the comparison crop.

1. The header is a title and one grey line. Status is a word inside that line, and nothing shows the control state.
2. The work plan is a wall of text. Each step has a "Done", "Next" or "Blocked" label above it and no state icon. It is open by default and pushes the transcript below the fold.
3. "Refresh" is a full-size bordered button beside the plan, the loudest control on the screen, for the least important action.
4. A double rule and an empty band sit between the tabs and the first message.
5. The transcript is pinned left at 720 px, leaving a dead gutter on the right at 1280 wide.
6. You and Assistant look the same: a grey label above plain text, with a rule under every message.
7. Take control sits in a 40 px footer, as far as possible from the header that names what it controls.
8. Seat rows in the sidebar are uneven: the selected one is two lines, the rest one.

## Layout, top to bottom

1. **Screen header** (shared pattern). Row 1: task title at `TITLE_SIZE`, semibold, truncated. On the right, the status chip, then the one primary action, then a `...` overflow button. Row 2, in `META_SIZE` muted: role, project, model and cost, joined with " · ". Leave out unknown values. Never show $0 for an unknown cost.
2. **Tabs** sit on the header's bottom edge as underline tabs: Transcript, Terminal. One rule under the header and the tabs, never two.
3. **Plan strip**, collapsed by default to one 32 px row: a state icon, "Plan", "2 of 4", then the current step (or the blocked one) truncated. Expanding shows plan items (shared pattern), up to `TODO_PLAN_SCROLL_MAX_HEIGHT`. Refresh becomes an icon-only ghost button with a tooltip, shown only after a load fails. Hide the strip when the seat has no saved plan.
4. **Transcript.** Centred column, max 720 px, 24 px side padding, so the gutter splits evenly on both sides. Message blocks (shared pattern), with no rules between them and `spacing::LG` between turns. "Follow latest" floats at the bottom centre only when scrolled up.
5. **No footer.** The control state lives in the header chip. When you have control, a one-line notice ("Automatic delivery paused while you have control") sits above the terminal, not across the whole screen.

## One primary action

| Control state | Chip | Primary button | Overflow menu |
|---|---|---|---|
| Observing | Running, Waiting, Blocked, Failed or Dormant (seat status) | Take control (⌘⇧T) | Open task, Pause delivery, Undo file changes, Copy seat id |
| Taking control | "Taking control" with a spinner | Disabled "Take control" | Same |
| You have control | "You have control" (accent) | Hand back (⌘⇧T) | Same |
| Handing back | "Handing back" with a spinner | Disabled "Hand back" | Same |
| Blocked | "Control protected" (waiting colour) | Retry | Same |

Labels are one or two words. Sentences go in the chip tooltip or the notice line, never on a button. Unattended turn limits are not in the app (Tayo, 2026-10-26). They are CLI only.

## Type scale

| Use | Token | Weight | Colour |
|---|---|---|---|
| Task title | `TITLE_SIZE` 15 | Semibold | `text` |
| Meta line, chip, tabs, buttons | `META_SIZE` 12 | Regular, active tab Medium | `text_muted`, active `text` |
| Plan items and message body | `BODY_SIZE` 13 | Regular | `text`, done items `text_muted` |
| Role label on tool and system rows | `LABEL_SIZE` 11 | Medium | `text_faint` |
| Code, paths, terminal | Mono 12 | Regular | `text` |

No raw `px(11.)`, `px(12.)` or `px(16.)` in the view. Spacing uses `spacing::*` only.

## States

- **Loading:** the header is real, with three skeleton message blocks. Never an empty pane.
- **No run yet:** "No messages in this run yet" centred in the column, with the seat status in the chip.
- **Transcript error:** an inline line in the column with Retry, and the header stays.
- **Plan error:** the strip row says "Couldn't load the plan", with the Refresh icon button.
- **900 wide:** the column fills the width with 16 px padding. The overflow menu stays and the meta line truncates from the end.
- **Light and dark:** all colours come from `Theme`. Check both before opening the PR.

## Keyboard

⌘⇧T toggles control. Tab order: primary action, overflow, tabs, plan strip, transcript. In the transcript, J and K move between messages and Escape returns to the sidebar. The overflow menu opens with Enter or Space and closes with Escape, returning focus to its button.
