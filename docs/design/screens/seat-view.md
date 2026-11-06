# Seat view

User job: "Watch a seat, take over, hand back." The seat view is one chat with the seat. There are no Transcript or Terminal tabs and no separate terminal view.

## Layout, top to bottom

1. **Screen header** (shared pattern). Row 1: task title at `TITLE_SIZE`, semibold, truncated. On the right, the status chip, then Hand back while you have control, then a `...` overflow button. Row 2, in `META_SIZE` muted: role, project, model and cost, joined with " · ". Leave out unknown values. Show the project only when it is not the open project, and capitalise the role ("Implementer"). Never show $0 for an unknown cost. One rule under the header.
2. **Plan strip**, collapsed by default to one 32 px row: a state icon, "Plan", "2 of 4", then the current step (or the blocked one) truncated. Seat-state wording is for a person: a stopped seat reads "Waiting: this seat needs to be restarted" in the waiting colour, never "Blocked: Resume work after seat recovery" or other system language, and never red. A "Stale" chip is followed by muted text saying why ("not updated since the seat stopped"), visible without hovering. Expanding shows plan items (shared pattern), up to `TODO_PLAN_SCROLL_MAX_HEIGHT`. Refresh becomes an icon-only ghost button with a tooltip, shown only after a load fails. Hide the strip when the seat has no saved plan.
3. **Chat.** Centred column, max 720 px, 24 px side padding, so the gutter splits evenly on both sides. Message blocks (shared pattern), with no rules between them and `spacing::LG` between turns. Commands the seat runs and their output are tool rows in the chat, collapsed to one line and expanded on click (mono, scrolls inside the row past 12 lines). "Follow latest" floats above the composer only when scrolled up.
4. **Composer**, pinned to the bottom of the chat column, same width. Reuse `ComposerPill` (the New work composer) with the seat fixed, so there is one composer in the app. Placeholder while observing: "Message Builder". Enter sends, Shift-Enter adds a line. Attach and drop controls remain hidden until that Runtime route supports them; see the [composer attachment target](hull.md#attachments-and-file-drop).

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

**Waiting messages after hand back (decided 2026-11-04).** The notice lists each waiting message, one row each, with the first line of its text. A row has Discard always. It has Send only when this app can still send it as it was meant to go. When it cannot (the message came from the CLI or from before this view opened), the row shows "Can't send from here" in muted text beside Discard, and nothing else. Never say "open from the original session". The count in the notice stays accurate either way. Discard asks for no confirmation and can be undone only by the sender sending again.

**Compacting a seat's context.** Typing /compact in an idle seat's composer compacts that seat's conversation. The composer clears like any send. The chat shows the contract in [hull.md](hull.md#context-usage-and-compaction-seat-view-and-hull-chat): one centred "Context compacted · {time}" divider after a confirmed compaction, and the saved summary under it as an expandable muted system note, never as a "You" message and never as a user bubble. While it runs, show "Compacting…" as a tool-style row, not as an assistant reply. If it fails, one inline line with Retry. /compact is not offered while the seat is running.

**Tool rows and hooks.** A hook that blocks a tool call shows once, as one denied card for that tool call. Title "Blocked: {what it tried}" (verb plus file or command from the tool call, for example "Blocked: write todo.txt"), "Denied" on the right in the waiting colour (never red "Failed"), and one muted plain reason line such as "A project rule stopped this." If the tool or target is missing, the title is "Blocked: a tool action" and the reason line still shows. Expanded shows the reason text only. Never print PreToolUse, hook names, script names, exit codes or hook JSON. A bare "Tool" label row with no content is never shown. An empty process exit row under it (no output, only an exit code) is not shown. A row that carries real output stays. Hook lifecycle lines ("Completed: SessionStart"), System prompt text and hook labels never appear as chat rows. They are internal detail, not part of the conversation. The stored transcript is not changed, only what the chat shows.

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

- **Loading:** the header is real, with three skeleton message blocks and the composer. Never an empty pane, and never several bare "Loading..." lines. Past about 10 seconds the area adds "Taking longer than usual" with a Retry button, whatever the cause.
- **No run yet:** "No messages yet" centred in the column, with the composer ready. Sending starts the seat.
- **Unknown run:** keep the draft editable. Show “Can't tell if {seat} is busy right now. Sending is paused.” with an inline Refresh action that reloads the project seat snapshot. Do not submit on Enter or Send. Local context and explicit recovery commands remain available.
- **Chat error:** an inline line in the column with Retry. The header and composer stay.
- **Plan error:** the strip row says "Couldn't load the plan", with the Refresh icon button.
- **900 wide:** the column and composer fill the width with 16 px padding. The overflow menu stays and the meta line truncates from the end.
- **Light and dark:** all colours come from `Theme`. Check both before opening the PR.

## Keyboard

Opening a seat focuses the composer. ⌘⇧T takes control or hands back. Tab order: Hand back (when shown), overflow, plan strip, chat, recovery actions (including Refresh when run status is unknown), composer editor and controls. Escape in the composer moves focus to the chat, where J and K move between messages and Escape again returns to the sidebar. The overflow menu opens with Enter or Space and closes with Escape, returning focus to its button.

**Saved summary note (opened).** The opened summary sits under its "Context compacted" divider in a contained note: `surface` fill (not `raised`, which equals `bg` in light), 1 px `border`, `SURFACE_RADIUS`, `spacing::SM` padding, indented to the chat column, body text in `text_muted` at `BODY_SIZE`. The "Hide summary" toggle stays above it, outside the box. No "System" label and no model prompt line (hide "Earlier conversation summary..." and any "Summarize the conversation..." line before display). A long summary scrolls inside the note after about 12 lines. Check light and dark: the box edge must be visible in both.

**Inside the saved summary note.** Keep the stored text exactly, only change how it is drawn. A line that is a known section name on its own (Objective, Decisions, Done, In progress, Blockers, Next steps, Relevant files) is a heading: `LABEL_SIZE`, semibold, `text` colour (one step darker than the muted body), `spacing::SM` above and `spacing::XXS` below, no rule or colon added. Lines under it are body text in `text_muted`, "- " items drawn as a plain list with the dash kept or a bullet, hanging indent. A blank line between sections is not doubled. Unknown lines stay body text. If the text does not match this shape, show it all as body text.
