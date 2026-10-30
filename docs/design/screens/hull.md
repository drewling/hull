# Hull (app-wide conversation)

User job: "Talk to Hull without choosing a project." Hull is Tayo's primary surface, the conversation he uses most. Inbox remains structured questions. Project leads can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: [seat-view chat](seat-view.md) without seat chrome. References are Codex home chat, Linear Ask and OpenCode desktop chat. Designer-approved first-increment exception: the Hull composer matches existing theme tokens and the composer treatment, without fake project chips or a microphone. Shared ComposerPill adoption belongs to the later routing increment.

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

## Later, when routing exists

Intended, not implemented: authorized project/pod/seat delegation, actionable routing rows with live status and unavailable-target handling, a "Waiting in Inbox" row, a real-step status chip and Loader mark. Reuse existing project authorization, work receipts and Inbox rather than treating a registered project as authority. Cmd-K "Go to Hull" and a View menu item are intended follow-ups, not current behavior.

The single hidden operator is planned Slice 05 machinery, not another visible conversation. Conversational voice is a future mode of this thread and needs its own spec. Neither ships in this increment.
