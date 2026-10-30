# Hull (app-wide conversation)

User job: "Talk to Hull without choosing a project." Hull is Tayo's primary surface, the conversation he uses most. Inbox remains structured questions. Project leads can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: [seat-view chat](seat-view.md) without seat chrome. References are Codex home chat, Linear Ask and OpenCode desktop chat. Designer-approved first-increment exception: the Hull composer matches existing theme tokens and the composer treatment, without fake project chips or a microphone. Shared ComposerPill adoption belongs to the later routing increment.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." and at most three quiet ghost prompts that fill the composer without sending. Layout target: the greeting at `TITLE_SIZE`, semibold, centred in the 720 px column, the composer directly under it, and the prompts as 28 px outline chips (not list rows with chevrons) under the composer, as in Claude Code and ChatGPT home. Shipped today is a small muted `META_SIZE` greeting, three chevron rows and the composer pinned far below. Once a first message is sent the composer returns to the bottom. Existing words only. SIMULATED crop: `~/.jcode/scratch/chatempty/chat-empty-annotated.png`.
- Sidebar: Hull above Inbox, unread dot without a count. Selecting Hull preserves the selected project. Keep the view and draft across navigation, focus composer on first creation only.

## States

| State | Current increment |
|---|---|
| Loading | Real header and loading text; do not admit sends before history and draft load. |
| Pending | Spinner and "Waiting for a reply…" only while the real submission is pending. |
| Completed | Durable answer in primary text. Completion while inactive marks the sidebar unread. |
| Failed or no provider | Keep input and show an explicit error. Missing configuration points to Settings. No success claim. |
| Uncertain after interruption | Preserve input, say the reply could not be confirmed and the message was not resent. Never silently redispatch. |
| History/draft load failed | Error and Retry loading; editor disabled until the saved state is available. |

Unsent drafts and transcript survive the supported restart path. Visual and live-provider acceptance are tracked in Slice 04 progress, not implied by this spec.

## Running turn (spec for the streaming PR)

Annotated crop on real Zeron frames: `~/.jcode/scratch/sbs/chat-running-annotated.png` (streaming-keyboard and attachment-wrap). Hull has no producer yet, so these are targets, not shipped behavior. Existing words only.

| State | Target |
|---|---|
| Idle | Composer as today, Send enabled when there is text. |
| Sending | Send becomes Stop at once. The user bubble shows. Above the composer, left, `META_SIZE` muted: spinner and "Waiting for a reply…". |
| Streaming | Same status line stays. Provisional text renders in primary text colour like a finished answer, no cursor block, no veil. The status line says it is unfinished. The transcript follows the tail unless the user scrolls up. |
| Stop | One button in the Send slot, same size and position, filled with a square glyph. Tooltip "Stop" with Esc. Never a second button beside Send. Typing stays live, Send is disabled while running. |
| Stopped | Keep the partial text. The status line goes away and a muted line under the answer says "Stopped". Send returns. Copy shows. Nothing is resent. |
| Error | Keep the partial text and the input. Under the answer, `status_error` line with the cause (existing failure copy) and a ghost Retry. Retry resends the same user message as a new turn, and says so only if the earlier one is known not delivered. For the Uncertain case keep today's no-resend wording and no Retry button. |
| Copy | User turn: muted Copy icon under the bubble, right aligned. Assistant turn: Copy appears once complete or stopped, not while streaming. Code block: header strip, language label left, Copy icon right, tooltip "Copy", becomes a check and "Copied" for 1.5 s. |

"Stopped" is final copy from product-partner. Every other word already exists.

## Context usage and compaction (seat view and Hull chat)

Annotated crop on real Zeron frames (context-usage): `~/.jcode/scratch/sbs/context-indicator-annotated.png`. Spec only. Claude Code Desktop has a similar glance control, with no cache-hit readout, and Hull matches that. The detailed breakdown stays in the existing /context inspector.

| State | Control under the composer, right | Tooltip |
|---|---|---|
| Normal (under 80 percent) | 16 px ring and the percent, `text_muted` | "Context window", "{used} / {limit} tokens", "{n} tokens remaining", muted "Latest completed report" |
| Nearing limit (80 to 94 percent) | ring and percent in `status_waiting` | first line "Context nearing limit", then as above |
| Nearly full (95 percent and over) | ring and percent in `status_error` | first line "Context nearly full", then as above. "At limit" is used only when measured at or above 100 percent |
| Compacted | unchanged ring, which follows the next report | transcript row, see below |
| Not reported, or stale after compaction | empty ring and an en dash, `text_muted` | "Context usage not reported yet" |

- **Not reported is never zero.** Zero percent is a measurement. If no report exists, or the first report after compaction has not arrived, show the not-reported state.
- **Latest completed report only.** Never per turn and never live. The tooltip says so in its third line. No cache-token or hit-rate line, per the cache-token plan.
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

## Later, when routing exists

Intended, not implemented: authorized project/pod/seat delegation, actionable routing rows with live status and unavailable-target handling, a "Waiting in Inbox" row, a real-step status chip and Loader mark. Reuse existing project authorization, work receipts and Inbox rather than treating a registered project as authority. Cmd-K "Go to Hull" and a View menu item are intended follow-ups, not current behavior.

The single hidden operator is planned Slice 05 machinery, not another visible conversation. Conversational voice is a future mode of this thread and needs its own spec. Neither ships in this increment.
