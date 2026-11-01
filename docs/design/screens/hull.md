# Hull (app-wide conversation)

User job: "Talk to Hull without choosing a project." Hull is Tayo's primary surface, the conversation he uses most. Inbox remains structured questions. Project leads can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: [seat-view chat](seat-view.md) without seat chrome. References are Codex home chat, Linear Ask and OpenCode desktop chat. Designer-approved first-increment exception: the Hull composer matches existing theme tokens and the composer treatment, without fake project chips or a microphone. Shared ComposerPill adoption belongs to the later routing increment.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." and at most three quiet ghost prompts that fill the composer without sending. Layout target: the greeting at `TITLE_SIZE`, semibold, centred in the 720 px column, the composer directly under it, and the prompts as 28 px outline chips (not list rows with chevrons) under the composer, as in Claude Code and ChatGPT home. The chat API needs no project, but the current App still uses its legacy project-bound bootstrap, so project-free startup is not accepted in this increment. Once a first message is sent the composer returns to the bottom. Existing words only. SIMULATED crop: `~/.jcode/scratch/chatempty/chat-empty-annotated.png`.
- Sidebar: Hull above Inbox, unread dot without a count. Selecting Hull preserves the selected project. Keep the view and draft across navigation, focus composer on first creation only.

## States

| State | Current increment |
|---|---|
| Loading | Real header and loading text; do not admit sends before history and draft load. |
| Sending | Send becomes Stop in the same slot, size and position; tooltip "Stop (Esc)". The user bubble shows. The muted status says "Waiting for a reply…". |
| Streaming | Show provisional assistant text as it arrives. Follow the tail only while the user remains at the end; show Follow latest after deliberate scroll-away. |
| Uncertain outcome | Keep any partial text only as muted “Unconfirmed partial reply,” without Copy. Show “Could not confirm the reply. This message was not resent.” Do not show “Stopped” or suggest retrying the send unless Runtime proves no delivery or effect. |
| Completed | Replace provisional text with the durable answer. Offer Copy beneath the answer. Show "Copied" for 1.5 seconds after copying. Completion while inactive marks the sidebar unread. |
| Failed | Keep the draft and any partial text with a clear failure. Do not offer Retry unless Runtime proves the earlier message was not delivered and retry is safe. |
| Uncertain after interruption | Preserve input and partial reply with "Could not confirm the reply. This message was not resent." No Retry or automatic replay. |
| History/draft load failed | Error and Retry loading; editor disabled until the saved state is available. |

Unsent drafts and transcript survive the supported restart path. Visual and live-provider acceptance are tracked in Slice 04 progress, not implied by this spec.

## Attach and paste (composer)

Closest gap to Claude Code Desktop and ChatGPT, which both take images, PDFs and files. Spec only, no runtime support claimed: the composer cannot attach anything today, and what the Runtime accepts (types, size limit, how the model receives them) decides what ships. Show only what Runtime can carry, never an attach button that silently drops files.

- **Affordance (later only, hidden in the first increment).** A ghost "+" icon button, `CONTROL_HEIGHT_SM`, first in the composer toolbar before the project chip, same 1 px border as Routine and the mic, tooltip and accessible name "Attach files". Enter or Space opens the native file picker, whose action is labelled "Attach". Other chips shift right.
- **Sources.** First increment: Cmd-V paste of a PNG or JPEG image only. Later only: the picker and drag from Finder, and non-image files. Text paste is unchanged.
- **First increment (design-architect contract, `foundation-interfaces.md` "Planned message attachments").** Pasted PNG or JPEG images only, text optional. At most 4 images, 5,000,000 bytes each, 10,000,000 total, 4096 px per side and 16 million pixels. Hull chat and seat composers use the same rules. Picker, drag and non-image files are the same UI but stay hidden until the contract enables them, so there is never an attach button that silently drops files. Later PDF and text files reuse the same chips.
- **Limit states.** A fifth image: the chip is not added and the one line under the row says "Could not attach {filename}. You can attach up to 4 images." Over size or pixel budget: "Could not attach {filename}. It is too large." Wrong type: "Could not attach {filename}. Only PNG and JPEG images are supported." Total over budget: same line naming the file that crossed it. All use the final failure copy, with the safe reason added. Other chips and the draft are kept, Send stays enabled for what is attached.
- **Drop target (later only).** While files are dragged over the window, the whole composer shows a dashed `accent` border, a faint accent tint and the centered words "Drop to attach" (product copy, final). Leaving the composer clears it. A drop of unsupported items shows the error below, not silence.
- **Chip row.** Attached items appear as chips in a wrapping row above the input, inside the composer card. Each chip is 28 px high, `CONTROL_RADIUS`, 1 px `border`, 24 px thumbnail for images or a file icon, the name truncated in the middle at `META_SIZE`, and a "×" button with tooltip "Remove" and accessible label "Remove {filename}". Hover and focus on the chip as other rows. Order is attach order.
- **Photo metadata note.** Shown once, beside the first image preview before send: "Photos may include location and other metadata." It is one muted `META_SIZE` line next to the chip row, not a modal and not a per-send gate, and it never blocks Send. Mark it seen only after it has actually been shown. Original metadata is kept, nothing is stripped. Non-image files never show it.
- **Remove.** × click, or Delete or Backspace on a focused chip. Removing never touches the draft text.
- **Errors.** A chip that cannot be attached stays in the row with `status_error` border and one line under the row at `META_SIZE`: "Could not attach {filename}. Try again." Use a specific safe reason when known, for example too large or not a supported type. Other attachments and the draft are kept. Never say a failed file was uploaded or sent. The chip's × removes it. Send is disabled only while an attachment is still reading, with the reason in the tooltip. Draft is always kept.
- **Send.** Sending with only attachments and no text is allowed if Runtime allows it. After send the chips move into the sent message in the transcript.
- **Keyboard.** First increment: Cmd-V pastes, Tab reaches the chips, then the input. Left and Right move between chips, Delete removes, Esc returns to the input. Later only: Tab reaches "+" before the chips, and the chord for Attach, picked through the keymap.
- **States.** Reading shows the loader on the chip. Disconnected or model unavailable keeps chips and says so in the existing notice line.
- **Reference.** zeron `crates/ui/src/composer/chip.rs` and `attachments.rs` (chip kinds, size limit, staged file). Learn pattern only, no code copied.
- **Annotated crop.** REAL Zeron composer with wrapping image chips, annotated: `~/.jcode/scratch/sbs/attach-annotated.png`. The earlier SIMULATED mock at `~/.jcode/scratch/attach/composer-attach-annotated.png` is superseded.

## Running turn (spec for the streaming PR)

Annotated crop on real Zeron frames: `~/.jcode/scratch/sbs/chat-running-annotated.png` (streaming-keyboard and attachment-wrap). The following remains the target spec, not evidence of full acceptance. This PR adds host-turn streaming; Runtime does not yet expose a confirmed-cancelled state, so the App does not claim "Stopped" after an unconfirmed stop. User-bubble and code-block Copy are not implemented. Existing words only.

| State | Target |
|---|---|
| Idle | Composer as today, Send enabled when there is text. |
| Sending | Send becomes Stop at once. The user bubble shows. Above the composer, left, `META_SIZE` muted: spinner and "Waiting for a reply…". |
| Streaming | Same status line stays. Provisional text renders in primary text colour like a finished answer, no cursor block, no veil. The status line says it is unfinished. The transcript follows the tail unless the user scrolls up. |
| Stop | One button in the Send slot, same size and position, filled with a square glyph. Tooltip "Stop" with Esc. Never a second button beside Send. Typing stays live, Send is disabled while running. |
| Stopped | Keep any partial text. When stopping is confirmed without an uncertain dispatched outcome, show a muted "Stopped" line, restore Send and allow Copy. For an uncertain outcome, show the uncertainty explanation instead. Nothing is resent. |
| Error | Keep the input and any partial text. Show the known cause under the answer. Offer Retry only when the earlier request is known not delivered and retry is safe. For an uncertain outcome, show the no-resend wording and no Retry button. |
| Copy | User turn: muted Copy icon under the bubble, right aligned. Assistant turn: Copy appears once complete or stopped, not while streaming. Code block: header strip, language label left, Copy icon right, tooltip "Copy", becomes a check and "Copied" for 1.5 s. |

“Stopped” is final copy from product-partner. Retry and failure copy is specified below.

## Retry and interrupted turns

Product decision for the streaming follow-on, not a claim that these controls or retry classifications already exist. Keep partial reply and any newer composer draft in every case. Put status under the affected reply and announce changes accessibly. Never infer retry safety from an error string.

| Situation | Copy and action |
|---|---|
| A safe automatic retry is actually underway | Show the known reason and real attempt count, for example “Connection interrupted. Retrying (2 of 3)…”. Do not display a count or retry status the Runtime has not supplied. Never auto-retry after a committed turn, cancellation, or uncertain effects. |
| Retryable failure, with a safe retry established | “Could not complete the reply. Try again.” Show **Retry** on that turn. It sends the same message as a new turn only when the earlier request is known not to have been delivered and there are no uncertain effects. Preserve the current draft. If that safety cannot be established, use the uncertain state instead. |
| Non-retryable failure | Show the known, safe reason and next step, for example “Could not connect. Check your provider settings.” Do not show Retry until the underlying issue can actually be retried. Do not expose raw provider errors or offer a settings link unless that destination works. |
| Outcome uncertain | “Could not confirm the reply. This message was not resent.” No Retry or automatic replay. Keep the original message and any partial reply visible so the user can review and choose what to do next. Do not imply the provider did or did not receive it. |
| User stopped | “Stopped”. Preserve any partial reply and draft. Do not silently resend. If the dispatched outcome is uncertain, show the uncertain explanation rather than claiming cancellation prevented effects. |
| Slice 10 loop-protection stop | Show the actual stop reason and a separate **Retry** only when the explicit Runtime interrupted-run retry is available for that exact run and is safe. Acknowledging the Inbox item is not retrying. Preserve the prior transcript and distinguish this operation from sending a new Hull chat turn. |

Reference checked 2026-10-30: [OpenAI troubleshooting](https://help.openai.com/en/articles/7996703-troubleshooting-chatgpt-error-messages) suggests Stop then Regenerate for a stuck ChatGPT response. Hull's stricter no-replay rule for uncertain effects follows its own runtime contract, not a claim about ChatGPT.

## User journey acceptance

These checks describe the target, not evidence that it ships. QA uses a disposable Runtime and an approved route. For real model checks use Claude Haiku 5.5 at low effort with a tiny prompt such as "hi". Never use owner data as a fixture. Record the exact build, route, observed result and any untested state. Do not start a duplicate proof while another owner is running it.

- **Empty:** Open Hull with no history. The greeting and composer appear, and choosing a suggested prompt fills the draft without sending it.
- **Send:** Enter "hi" and Send. One user message appears and one assistant reply completes; navigating away and back preserves the conversation and any new unsent draft.
- **Streaming:** During a real or controlled streaming turn, provisional text appears while the status says the reply is pending. Typing a new draft remains possible and does not submit it. If a tiny live reply completes too quickly, use a controlled stream for this state and report that separately.
- **Stop:** During an active controlled or live stream, activate Stop. Retain any partial text and do not automatically resend. Show "Stopped" only when stopping is confirmed without an uncertain dispatched outcome; otherwise show the uncertain explanation. Check Escape only when the binding is implemented.
- **Copy:** Copy a completed or stopped assistant reply and verify the clipboard equals the visible text. For a code block, verify its Copy action copies the block, not the whole conversation.
- **Safe retry:** With a controlled known-undelivered failure, retain input and any existing partial text, show the real failure and Retry, and verify one explicit Retry creates one new attempt. A permanent error offers only a relevant recovery action.
- **Uncertain:** With a controlled interrupted or uncertain delivery, retain the input and partial output, show "Could not confirm the reply. This message was not resent.", offer no resend Retry, and observe no automatic redispatch.
- **Attachments, when the Runtime path lands:** Paste a small supported PNG or JPEG into the draft. See its preview and the first-image metadata note before sending; remove it and verify the text and other images remain. Send a tiny image with a tiny prompt on each route actually claimed to support images, and verify the persisted transcript references the same image after restart. Use a fake provider for malformed or oversized images, unsupported or unknown capability, dispatch failure and uncertain outcome: each must show an honest error, preserve the draft and never silently resend or drop an image. File picker, drag and drop, PDF and text files are not part of the first paste-only contract. Do not claim route support from fake tests alone.

## Context usage and compaction (seat view and Hull chat)

Annotated crop on real Zeron frames (context-usage): `~/.jcode/scratch/sbs/context-indicator-annotated.png`. Spec only. Claude Code Desktop has a similar glance control, with no cache-hit readout, and Hull matches that. The detailed breakdown stays in the existing /context inspector.

| State | Control under the composer, right | Tooltip |
|---|---|---|
| Normal (under 80 percent) | 16 px ring and the percent, `text_muted` | "Context window", "{used} / {limit} tokens", "{n} tokens remaining", muted "Latest completed report" |
| Nearing limit (80 to 94 percent) | ring and percent in `status_waiting` | first line "Context nearing limit", then as above |
| Nearly full (95 percent and over) | ring and percent in `status_error` | first line "Context nearly full", then as above. "At limit" is used only when measured at or above 100 percent |
| Compacted | unchanged ring, which follows the next report | transcript row, see below |
| Not reported, or stale after compaction | empty ring and an en dash, `text_muted` | "Context usage not reported yet" |
| Near limit (80 to under 95 percent) | ring and percent in `status_waiting` | same, with "Context nearing limit" |
| Nearly full (95 percent and over) | ring and percent in `status_error` | same, with "Context nearly full" |
| Compacted | unchanged ring, which follows the next report | transcript row, see below |
| Not reported | empty ring and an en dash, `text_muted` | "Context usage not reported yet" |

- **Not reported is never zero.** Zero percent is a measurement. If no report exists, or the first report after compaction has not arrived, show the not-reported state.
- **Latest completed report only.** Never imply the report is live. Show used, limit, remaining and percent only when reported or validly derived from reported values, and label estimates. No cache-token or hit-rate line, per the cache-token plan.
- **Thresholds are display cues.** They do not trigger compaction or assert the model is at its limit. Use "At limit" only for a measurement at or above 100 percent.
- **Colour is never the only cue.** The percent stays printed in every state. Thresholds use existing `status_waiting` and `status_error`, no new tokens.
- **Compaction.** A centred, muted `META_SIZE` divider row in the transcript: "Context compacted" with the time, shown only for a confirmed completed compaction. Nothing is claimed about what was dropped. It is a row in the transcript, not a toast.
- **Thresholds are display cues.** 80 and 95 percent are not a claim of exact capacity and not an automatic compaction trigger.
- **Only reported or validly derived values.** Show used, limit, remaining and percent only when genuinely reported or derived from reported values. Label an estimate "Estimated". No inferred totals, no zero.
- **"Latest completed report"** is shown only when that report really is the source.
- **Keyboard.** The control is a tab stop after the composer actions, Enter opens the /context inspector, tooltip shows on focus as well as hover. Accessible label "Context window, {percent} percent used" or "Context window, not reported".
- **Placement.** Seat view composer and Hull chat composer use the same control and the same position. It sits outside the text field so it never overlaps typed text.
- **Reference.** zeron `docs/screenshots/context-usage/` (normal, near capacity, unavailable). Learn pattern only.

### Exact values for the context ring (core-app-split)

- **Position.** In the composer footer row, right of the hint text and left of the Send pill, `spacing::XS` from each. Never inside the text field. Row height unchanged, 28 px (`COMPOSER_ACTION_SIZE`), control vertically centred.
- **Control.** Whole control is a ghost-style button, `h(24)`, `px(spacing::XS)`, `CONTROL_RADIUS`, hover `theme.hover`, focus `keyboard_focus_ring`. Content: 16 px ring (`WAITING_MARK_INLINE_SIZE`), `spacing::ICON_GAP`, percent in `META_SIZE` tabular, for example "42%". Percent has no space before the sign.
- **Ring.** Track 2 px stroke in `border`, progress arc 2 px in the state colour, round cap, starting at 12 o'clock and running clockwise. Not reported: track only, and the percent slot shows an en dash.
- **State colours.** Under 80: ring and text `text_muted`. 80 to 94: both `status_waiting`. 95 and over: both `status_error`. Not reported: both `text_muted`, no arc.
- **Tooltip.** Standard kit tooltip, lines in this order: first line "Context window" (or "Context nearing limit", "Context nearly full" in those states), "{used} / {limit} tokens", "{n} tokens remaining", then "Latest completed report" muted. Not reported has the single line "Context usage not reported yet". Numbers use thousands separators.
- **Compaction divider.** Transcript row, centred, `META_SIZE` `text_muted`, hairline `border` either side with `spacing::SM` gaps, text "Context compacted · {time}", `my(spacing::MD)`.
- **Frames.** Normal, nearing, nearly full, not reported, each light and dark, plus one focused with the tooltip, and the divider in a transcript.

Copy is final from product-partner (04:29Z): "Context compacted", "Latest completed report", "Context nearing limit", "Context nearly full", "Context usage not reported yet". "Context window" follows Zeron.

## Voice interaction copy

For the voice work in progress, use "To record, run hull voice install in Terminal." when the model is missing, "Transcribing…" and "Canceling…" for in-progress states, and "Esc to cancel" only where Escape actually cancels. After an observed install failure, the proposed copy is "Could not install the voice model. Try running hull voice install in Terminal again." These words are not evidence that the controls or installation are available in a released build.
## Voice interaction copy

- Missing model: "Voice model not installed. Run hull voice install in Terminal." Disabled Record tooltip: "Install the voice model to record." For other disabled states, give the actual reason instead of a shortcut.
- Only after an observed install failure: "Could not install the voice model. Try running hull voice install in Terminal again."
- In-progress states: "Transcribing…" and "Cancelling…". Show "Esc to cancel" only where Escape is actually bound and verified to cancel.

These are product copy decisions for the existing voice work, not evidence of a running implementation.


## Later, when routing exists

Intended, not implemented: authorized project/pod/seat delegation, actionable routing rows with live status and unavailable-target handling, a "Waiting in Inbox" row, a real-step status chip and Loader mark. Reuse existing project authorization, work receipts and Inbox rather than treating a registered project as authority. Cmd-K "Go to Hull" and a View menu item are intended follow-ups, not current behavior.

The single hidden operator is planned Slice 05 machinery, not another visible conversation. Conversational voice is a future mode of this thread and needs its own spec. Neither ships in this increment.
