# Hull (app-wide conversation)

User job: "Talk to Hull without choosing a project." Hull is the primary chat and delegates project work to seats. The first shipped increment is genuine host-only plain-text chat without delegation yet. Inbox remains structured questions, and project-local leads remain seats. Until delegation lands the composer states: "Chat only for now. Hull cannot delegate project work from this conversation yet."

Build target: [seat-view chat](seat-view.md) without seat chrome. References are Codex home chat, Linear Ask and OpenCode desktop chat. Designer-approved first-increment exception: a host-only composer matches existing theme tokens and the composer treatment, without fake project chips or a microphone. Shared ComposerPill adoption belongs to the later routing increment.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." and at most three quiet ghost prompts that fill the composer without sending. The chat API needs no project. The current App still uses its legacy project-bound bootstrap, so project-free startup is not accepted in this increment.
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

## Later, when routing exists

Intended, not implemented: authorized project/pod/seat delegation, actionable routing rows with live status and unavailable-target handling, a "Waiting in Inbox" row, a real-step status chip and Loader mark. Reuse existing project authorization, work receipts and Inbox rather than treating a registered project as authority. Cmd-K "Go to Hull" and a View menu item are intended follow-ups, not current behavior.

The single hidden operator is planned Slice 05 machinery, not another visible conversation. Conversational voice is a future mode of this thread and needs its own spec. Neither ships in this increment.
