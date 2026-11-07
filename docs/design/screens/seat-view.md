# Seat view

User job: "Watch a seat and talk to it." The seat view is one chat with the seat. There are no Transcript or Terminal tabs and no separate terminal view.

## Layout, top to bottom

1. **Screen header** (shared pattern). Row 1: task title at `TITLE_SIZE`, semibold, truncated. With no current task the title is the seat name ("Builder"), never "No current task" (that phrase is for sidebar rows only, where the seat name sits beside it) and never blank; the role stays on row 2. On the right, the status chip, then a `...` overflow button. Row 2, in `META_SIZE` muted: role, project, model and cost, joined with " · ". Leave out unknown values. Show the project only when it is not the open project, and capitalise the role ("Implementer"). Never show $0 for an unknown cost. One rule under the header.
2. **Plan strip**, collapsed by default to one 32 px row: a state icon, "Plan", "2 of 4", then the current step (or the blocked one) truncated. Seat-state wording is for a person: a stopped seat reads "Waiting: this seat needs to be restarted" in the waiting colour, never "Blocked: Resume work after seat recovery" or other system language, and never red. The "Stale" chip carries its reason, "This seat hasn't checked in recently.", in its tooltip and accessible name only; do not add inline stale explanation. Expanding shows plan items (shared pattern), up to `TODO_PLAN_SCROLL_MAX_HEIGHT`. After a load fails the strip row says "Couldn't load the plan" with a ghost text button "Retry" (accessible name "Retry loading saved steps"), shown only then. It is text, not an icon-only Refresh, so it needs no tooltip. Hide the strip when the seat has no saved plan. The strip uses the same centred column width as the transcript, so its edges line up with the messages and composer, with no band or fill that runs wider than the column.
3. **Chat.** Centred column, max 720 px, 24 px side padding, so the gutter splits evenly on both sides. Message blocks (shared pattern). User messages are right-aligned bubbles that hug their text, up to about 80% of the column, same treatment as the Hull chat. Assistant text is plain, left aligned and unboxed. No rules between them and `spacing::LG` (24 px) between turns, measured from the bottom of one turn's visible content (bubble edge or last text line) to the top of the next. Hover Copy overlays the message corner and reserves no height, and paragraphs inside one assistant message are `spacing::SM` apart, not turn-spaced. At 900 px wide the visible gap between a bubble and the next reply should read about 24 px, not 48. Commands the seat runs and their output are tool rows in the chat, collapsed to one line and expanded on click (mono, scrolls inside the row past 12 lines). "Follow latest" floats above the composer only when scrolled up. **Message Copy.** Each message has a muted Copy icon at the right of its row, hidden until the row is hovered or the icon has keyboard focus, tooltip "Copy". Tab reaches it, so it is never pointer-only. Tool rows copy the full tool response and say so in the tooltip.
4. **Composer**, pinned to the bottom of the chat column, same width. One surface: the outer card is the only bordered box, and the text input inside it has no border or fill of its own (focus shows as a ring on the card). Recovery notices (sign in, Refresh) are one line above the card, one action first, never two sign-in buttons beside a wrapped notice plus a second warning inside the card. While provider sign-in is the primary action, the model chip recedes: it stays a working chip but goes quiet: `text_muted` label of the saved model (or "No model"), no border at rest, no warning icon, no amber, because the sign-in action above the card already says what is wrong. It still opens the model menu on click, Enter or Space, is a Tab stop with the normal focus ring, shows the outline on hover and focus, and has a tooltip "Change model". Signing in must never block switching the seat to another configured provider or model. It returns to the normal outline chip once a provider is signed in. Reuse `ComposerPill` (the New work composer) with the seat fixed, so there is one composer in the app. Placeholder while observing: "Message Builder". Enter sends, Shift-Enter adds a line. Attach and drop controls remain hidden until that Runtime route supports them; see the [composer attachment target](hull.md#attachments-and-file-drop).

## Status chip

The header chip label is one word. Its tooltip and accessible name say the same sentence, so keyboard and screen reader users get the reason too. The chip is a Tab stop only when it has a tooltip worth reading (all states below do).

| Label | Tooltip and accessible name | Colour |
|---|---|---|
| Running | "This seat is working." | running |
| Waiting | "This seat is waiting for something." | waiting |
| Idle | "This seat is idle." | muted |
| Failed | "This seat's latest run failed." | `status_error` |
| Stale | "This seat hasn't checked in recently." | waiting |
| Unknown | "Hull can't tell what this seat is doing right now." | muted |

Target: no "Human" or "You have control" state, because Tayo decided on 2026-11-06 that take-control goes away. It is not shipped yet: #1875 is still open and the current take-control controls and the Human chip remain until that removal lands (see #1950). Once it lands, if the runtime still reports Human, show the seat as Idle or Running by its run state and never claim the user has control.

There is no footer and no tab bar.

## Messaging a seat

There is no take-control or hand-back mode (Tayo, 2026-11-06). The composer is always enabled and Enter sends, except when the run state is unknown (see "Unknown run" below). The seat view has no control chip, Hand back button, "Automatic messages wait" notice or waiting-messages list. A message sent while the seat is running is accepted for its next turn, and the chat shows that it is waiting for that turn. The message appears at once as a normal bubble, with one muted `META_SIZE` line under it, right-aligned with the bubble: "Waiting for {seat}'s next turn" (seat name, for example "Waiting for Builder's next turn"). The line disappears when the seat picks the message up, with no other change to the bubble. It is not an error colour and has no spinner. If the message cannot be delivered, the line becomes "Couldn't send. Try again." with a ghost Retry. Automatic messages and Inbox answers arrive normally and never touch an unsent draft in the composer. The overflow menu is keyboard operable and includes only actions implemented for the selected seat; currently Copy seat id is the supported action.

**Compacting a seat's context.** Typing /compact in an idle seat's composer compacts that seat's conversation. The composer clears like any send. The chat shows the contract in [hull.md](hull.md#context-usage-and-compaction-seat-view-and-hull-chat): one centred "Context compacted · {time}" divider after a confirmed compaction, and the saved summary under it as an expandable muted system note, never as a "You" message and never as a user bubble. While it runs, show "Compacting…" as a tool-style row, not as an assistant reply. If it fails, one inline line with Retry. /compact is not offered while the seat is running.

**Tool rows and hooks.** A hook that blocks a tool call shows once, as one denied card for that tool call. Title "Blocked: {what it tried}" (verb plus file or command from the tool call, for example "Blocked: write todo.txt"), "Denied" on the right in the waiting colour (never red "Failed"), and one muted plain reason line such as "A project rule stopped this." If the tool or target is missing, the title is "Blocked: a tool action" and the reason line still shows. Expanded shows the reason text only. Never print PreToolUse, hook names, script names, exit codes or hook JSON. A bare "Tool" label row with no content is never shown. An empty process exit row under it (no output, only an exit code) is not shown. A row that carries real output stays. Hook lifecycle lines ("Completed: SessionStart"), System prompt text and hook labels never appear as chat rows. They are internal detail, not part of the conversation. The stored transcript is not changed, only what the chat shows.

**Tool card title and collapsed line.** A collapsed card is one header row (chevron, title, status word) plus an optional second line for the result summary. The title is the verb plus what it acted on, in `META_SIZE` semibold `text`: "Write todo.txt", "Run cargo test", "Read README.md". Use the file name or the command, truncated at the end, never the raw tool id and never a host prefix such as "project · Write File". The optional second line is one muted `META_SIZE` result summary, a single line truncated at the end: the first line of output, "3 files changed", or the short error reason. Leave the line out when the result is empty or still running (the status word says Running). Expanded shows the full result, as today. Same in light and dark. A card with a missing target is titled by the verb alone ("Write a file"), never blank.

**Tool row polish (picks from Tayo's chat reference, 2026-11-07, [image](../references/tayo-chat-tool-calls-composer.png)).** Inspiration, not a rebuild. Adopted, using existing icons and tokens only:
- **Leading status icon.** The collapsed tool row starts with a 16 px status icon in the title's slot: a check in `text_muted` when done, the existing spinner while running, a dotted circle while pending, `status_error` mark for failed, `status_waiting` mark for denied. The right-hand status word then shows only for Running, Failed and Denied, not "Done".
- **Nested rail.** Expanded content sits under a 1 px `border` vertical rule on the left, indented `spacing::SM`, so it reads as belonging to its row.
- **Code and file results.** The expanded header row shows a file icon, the path in mono, and a muted language tag at the right. Code blocks show muted line numbers in a fixed-width gutter. Not adopted: highlighted "Relevant" lines and the flagged-lines summary, because Hull has no source for them.
- **Not adopted.** A per-row Stop pill (the composer has the one Stop control), a type icon next to the status icon (the verb in the title already says it), and a Mode dropdown (Hull has no modes). A provider mark on the model chip is optional and only if the asset already exists.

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

- **Loading a seat's history:** never "No transcript entries yet" while the transcript, plan or model is still loading. Show the skeleton blocks until the load settles, then either the messages or "No messages yet".
- **Loading:** the header is real, with three skeleton message blocks and the composer. Never an empty pane, and never several bare "Loading..." lines. Past about 10 seconds the area adds "Taking longer than usual" with a Retry button, whatever the cause.
- **No run yet:** "No messages yet" centred in the column, with the composer ready. Sending starts the seat.
- **One notice at a time.** The composer shows one recovery notice. When the run state is unknown and a provider is also signed out, the Unknown run notice wins and sign-in waits until it clears, because Refresh is quick and the status may resolve itself. The seat's generic "Resume work after seat recovery" and the provider sign-in prompt never appear beside it. Unknown run always pauses sending, whatever the provider state.
- **Unknown run:** keep the draft editable. Show “Can't tell if {seat} is busy right now. Sending is paused.” with an inline Refresh action that reloads the project seat snapshot. Do not submit on Enter or Send. Local context and explicit recovery commands remain available.
- **Chat error:** an inline line in the column with Retry. The header and composer stay.
- **Plan error:** the strip row says "Couldn't load the plan", with the ghost "Retry" button.
- **Provider check failure:** the composer says exactly "Couldn't check your providers. Open Settings > Providers." Do not say provider settings are unavailable or imply missing sign-in when Hull could not inspect provider state.
- **900 wide:** the column and composer fill the width with 16 px padding. The overflow menu stays and the meta line truncates from the end.
- **Light and dark:** all colours come from `Theme`. Check both before opening the PR.

## Keyboard

Opening a seat focuses the composer. Tab order: overflow, plan strip, chat, recovery actions (including Refresh when run status is unknown), composer editor and controls. Escape in the composer moves focus to the chat, where J and K move between messages and Escape again returns to the sidebar. The overflow menu opens with Enter or Space and closes with Escape, returning focus to its button.

**Saved summary note (opened).** The opened summary sits under its "Context compacted" divider in a contained note: `surface` fill (not `raised`, which equals `bg` in light), 1 px `border`, `SURFACE_RADIUS`, `spacing::SM` padding, indented to the chat column, body text in `text_muted` at `BODY_SIZE`. The "Hide summary" toggle stays above it, outside the box. Structured summaries show the display-only label "Summary up to this checkpoint" before their sections, clarifying that the note describes the conversation covered by this compaction; do not alter saved summary text. No "System" label and no model prompt line (hide "Earlier conversation summary..." and any "Summarize the conversation..." line before display). A long summary scrolls inside the note after about 12 lines. Check light and dark: the box edge must be visible in both.

**Inside the saved summary note.** Keep the stored text exactly, only change how it is drawn. A line that is a known section name on its own (Objective, Decisions, Done, In progress, Blockers, Next steps, Relevant files) is a heading: `LABEL_SIZE`, semibold, `text` colour (one step darker than the muted body), `spacing::SM` above and `spacing::XXS` below, no rule or colon added. Lines under it are body text in `text_muted`, "- " items drawn as a plain list with the dash kept or a bullet, hanging indent. A blank line between sections is not doubled. Unknown lines stay body text. If the text does not match this shape, show it all as body text.

**Saved summary behavior.** A Markdown heading line ("## Decisions", "# Objective") also draws as a heading, without the hashes. The "Show summary" / "Hide summary" toggle is a Tab stop, Enter or Space toggles it, it has a focus ring, and focus stays on it after toggling. The expanded note scrolls past about 12 lines with a visible continuation cue: a short `surface` fade at the bottom edge while more text is below, gone at the end, and the scroll area is keyboard scrollable once focused. Scope is the summary note only, not the rest of the Seat screen. The toggle is a quiet text button ("Show summary" / "Hide summary" with a chevron, `META_SIZE`, `text_muted`, hover and focus like any ghost button) on the divider's line or directly under it, never a full-width bar, so the divider, toggle and note read as one event with a single bordered surface. Opening the summary scrolls so the top of the note is visible, and never leaves it clipped at the window edge with no cue.
