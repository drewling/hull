# Hull (app-wide conversation)

User job: "Talk to Hull without choosing a project." Hull is Tayo's primary surface, the conversation he uses most. Inbox remains structured questions. Project leads can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: [seat-view chat](seat-view.md) without seat chrome. References are Codex home chat, Linear Ask and OpenCode desktop chat. Designer-approved first-increment exception: the Hull composer matches existing theme tokens and the composer treatment, without fake project chips or a microphone. Shared ComposerPill adoption belongs to the later routing increment.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." Layout target: the greeting at `TITLE_SIZE`, semibold, centred in the 720 px column, the composer directly under it, and the prompts as 28 px outline chips under the composer, as in Claude Code and ChatGPT home. Chips fill the composer without sending. Once a first message is sent the composer returns to the bottom. Existing words only. SIMULATED crop: `~/.jcode/scratch/chatempty/chat-empty-annotated.png`.
- Sidebar: Hull above Inbox, unread dot without a count. Selecting Hull preserves the selected project. Keep the view and draft across navigation, focus composer on first creation only.

## States

| State | Current increment |
|---|---|
| Loading | Real header and loading text; do not admit sends before history and draft load. |
| Sending | Send becomes Stop in the same slot, size and position; tooltip "Stop (Esc)". The user bubble shows. The muted status says "Waiting for a reply…". |
| Streaming | Show provisional assistant text as it arrives. Follow the tail only while the user remains at the end; show Follow latest after deliberate scroll-away. |
| Uncertain outcome | Keep any partial text only as muted “Unconfirmed partial reply,” without Copy. Explain that the outcome is uncertain and the message was not resent. Do not show “Stopped” or suggest retrying the send unless Runtime proves no delivery or effect. |
| Completed | Replace provisional text with the durable answer. Offer Copy beneath the answer. Show "Copied" for 1.5 seconds after copying. Completion while inactive marks the sidebar unread. |
| Failed | Keep the draft and any partial text with a clear failure. Do not offer Retry unless Runtime proves the earlier message was not delivered and retry is safe. |
| Uncertain after interruption | Preserve input and partial reply with "Could not confirm the reply. This message was not resent." No Retry or automatic replay. |
| History/draft load failed | Error and Retry loading; editor disabled until the saved state is available. |

Unsent drafts and transcript survive the supported restart path. Visual and live-provider acceptance are tracked in Slice 04 progress, not implied by this spec.

## Later, when routing exists

Intended, not implemented: authorized project/pod/seat delegation, actionable routing rows with live status and unavailable-target handling, a "Waiting in Inbox" row, a real-step status chip and Loader mark. Reuse existing project authorization, work receipts and Inbox rather than treating a registered project as authority. Cmd-K "Go to Hull" and a View menu item are intended follow-ups, not current behavior.

The single hidden operator is planned Slice 05 machinery, not another visible conversation. Conversational voice is a future mode of this thread and needs its own spec. Neither ships in this increment.
