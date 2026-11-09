# Hull (app-wide conversation)

User job: "Get things done across my projects by talking to Hull." Hull chat is Tayo's primary surface, the conversation he uses most. It is the Hull lead: his PM across every project, with the operator as its sidekick for staffing and repairs. It reads projects, seats, status and the Inbox, passes instructions to project leads and seats, and reports their results back in this chat. Inbox remains structured questions. Project leads and seats can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: Hull chat is a seat on the shared harness and renders through [seat-view chat](seat-view.md) without seat chrome. It is not a separate chat system. References are [Cursor chat](../references/mobbin/01-cursor-agent-chat.webp), [Langdock chat](../references/mobbin/04-langdock-agent-chat.webp) and [Gemini home](../references/mobbin/15-gemini-agent-home.webp). The composer is the shared ComposerPill.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." and at most three quiet ghost prompts that fill the composer without sending. Layout target: the greeting at `TITLE_SIZE`, semibold, centred in the 720 px column, the composer directly under it, and the prompts as 28 px outline chips (not list rows with chevrons) under the composer, as in Claude Code and ChatGPT home. The chat API needs no project, but the current App still uses its legacy project-bound bootstrap, so project-free startup is not accepted in this increment. Once a first message is sent the composer returns to the bottom. Existing words only. SIMULATED crop: `~/.jcode/scratch/chatempty/chat-empty-annotated.png`.
- Sidebar: Hull above Inbox, unread dot without a count. Selecting Hull preserves the selected project. Keep the view and draft across navigation, focus composer on first creation only.

## Conversation states

Reference for a running chat: [Cursor chat](../references/mobbin/01-cursor-agent-chat.webp). This is the target, not evidence of full acceptance. User-bubble and code-block Copy are implemented (`transcript/copy_tests.rs`).

| State | Current target |
|---|---|
| Loading | Show the real header and loading text. Keep sending disabled until history and draft load. |
| Idle | Show the composer; Send is enabled when it has text. |
| Sending | Replace Send with Stop in the same slot, size and position. Show the user bubble and a muted spinner above the composer: "Waiting for a reply…". |
| Streaming | Keep the status line. Show provisional assistant text in primary text colour without a cursor block or veil. Follow the tail until the user scrolls up; then show Follow latest. |
| Reply | Replace provisional text with the durable answer. Offer Copy beneath it; show "Copied" for 1.5 seconds after copying. Completion while inactive marks the sidebar unread. |
| Error | Keep the draft. Show the error and a plain Retry action. |
| Stop | One button in the Send slot with a square glyph and tooltip "Stop" with Esc. Never show a second button beside Send. Typing stays live, but Send is disabled while running. |
| History/draft load error | Show an error and Retry loading. Keep the editor disabled until saved state is available. |
| Copy | User turn: muted Copy icon beneath the bubble, right aligned. Assistant turn: Copy appears once complete, not while streaming. Code block: header strip, language label left, Copy icon right, tooltip "Copy", then a check and "Copied" for 1.5 seconds. |

Unsent drafts and transcript survive the supported restart path. Visual and live-provider acceptance are tracked in Slice 04 progress, not implied by this spec.

## Attachments and file drop

**Future target, not shipped:** Hull and seat composers currently send text only. The App and Runtime do not provide a composer attachment, image-paste or file-drop path. Keep the attach button, drop target, previews and attachment-only Send hidden until Runtime defines and supports the accepted content types, limits, provider transport and persisted transcript representation.

- Once enabled for a route, show a keyboard-accessible **Attach files** control that opens the native file panel, filtered to the types that route accepts. Allow multi-select only when the Runtime contract supports it. Accept Finder drops only on a supported composer target; show valid-target feedback while hovering and clear it on exit. Reject unsupported items visibly rather than silently discarding them.
- Stage only accepted items in a wrapping chip row above the editor. Show a safe filename and the preview or file icon the contract provides, with a named Remove action. Pending, accepted and failed states must be distinct. A failed item must not remove the draft or other accepted items; explain when sending is unavailable.
- Preserve ordinary text paste. Image paste is not specified or supported today. Do not set file types, size/count limits, metadata handling, attachment-only sending or provider availability in this screen spec; each follows the Runtime and product contract. Show an attachment as sent only after the durable turn confirms it.
- Apply the target only to Hull or seat routes explicitly supported by Runtime. A route without attachment support keeps the text composer and exposes no dead control.
- **References:** [Apple drag-and-drop guidance](https://developer.apple.com/design/human-interface-guidelines/drag-and-drop) and [AppKit open panel](https://developer.apple.com/documentation/appkit/nsopenpanel) for native interactions. Zed's GPUI drop surface and Zeron `crates/ui/src/composer/chip.rs` are pattern references only; confirm behavior against Hull's pinned GPUI version and Runtime contract. Do not copy reference code or product limits.
- **Reference:** [Gemini home](../references/mobbin/15-gemini-agent-home.webp) for the composer with attachments. It shows a pattern, not Hull support.

## User journey acceptance

These checks describe the target, not evidence that it ships. QA uses a disposable Runtime and an approved route. For real model checks use Claude Haiku 5.5 at low effort with a tiny prompt such as "hi". Never use owner data as a fixture. Record the exact build, route, observed result and any untested state. Do not start a duplicate proof while another owner is running it.

- **Empty:** Open Hull with no history. The greeting and composer appear, and choosing a suggested prompt fills the draft without sending it.
- **Send:** Enter "hi" and Send. One user message appears and one assistant reply completes; navigating away and back preserves the conversation and any new unsent draft.
- **Streaming:** During a real or controlled streaming turn, provisional text appears while the status says the reply is pending. Typing a new draft remains possible and does not submit it. If a tiny live reply completes too quickly, use a controlled stream for this state and report that separately.
- **Stop:** During an active controlled or live stream, activate Stop. Verify the composer becomes available when the turn settles and the result appears as a reply or error. Check Escape only when the binding is implemented.
- **Copy:** Copy a completed assistant reply and verify the clipboard equals the visible text. For a code block, verify its Copy action copies the block, not the whole conversation.
- **Error and Retry:** With a controlled failure, retain the draft, show the error and a plain Retry action, activate it, and confirm the turn resumes.
- **Attachments, once the Runtime contract enables them:** Verify the visible picker and drop target accept only supported types, reject unsupported files with clear feedback, preserve text and accepted items on failure, and expose remove controls to keyboard and assistive technology. After a confirmed send, verify the persisted turn represents the same accepted items. Test only the types, limits and routes the approved Runtime contract supports; do not infer support from a reference app or fake provider.

## Context usage and compaction (seat view and Hull chat)

The shared composer shows a 16 px context ring with the latest completed report's percentage. Its tooltip includes reported usage and remaining tokens, plus provider-reported prompt-cache hit rate and approximate savings per seat when available.

- **Colour cue.** Keep the percentage visible alongside the ring and use the existing `status_waiting` and `status_error` tokens.
- **Compaction.** After it completes, show a centred "Context compacted · {time}" divider and the saved summary beneath it as an expandable muted system note. While it runs, show "Compacting…" as a tool row; on failure, show one inline error with Retry. Keep the internal summary preamble out of the displayed note.
- **Keyboard and placement.** Use a 16 px ring with a printed percentage in a keyboard-accessible ghost control at the right of the shared composer footer, outside the text field. The tooltip appears on hover and focus.

## Voice interaction copy

For the voice work in progress, use "To record, run hull voice install in Terminal." when the model is missing, "Transcribing…" and "Canceling…" for in-progress states, and "Esc to cancel" only where Escape actually cancels. After an observed install failure, the proposed copy is "Could not install the voice model. Try running hull voice install in Terminal again." These words are not evidence that the controls or installation are available in a released build.

## Delegation in the chat

When the Hull lead hands work to a project lead or seat, the chat shows a row naming the target and its live status, linking to that seat. A target that is unavailable says so with the reason. A question waiting on Tayo shows "Waiting in Inbox" and links to it. Results come back as the Hull lead's reply. Use the existing project authorization, work receipts, delegation and Inbox paths. Cmd-K "Go to Hull" and a View menu item are follow-ups.

**First increment: one named project, one delegation, one result back (decided 2026-11-05).** No nested or multi-project routing yet.

| State | What the chat shows |
|---|---|
| Asked a project lead | One muted, single-line row in the tool-row style, not a bubble: "Asked {Lead} in {project}", then the live status chip. The whole row opens that seat. Hover, focus and pointer like any row that acts. |
| Target unavailable | "Can't reach {Lead} in {project}" with the plain reason on a second muted line (for example "The seat is stopped"). Show the seat link when it is available. |
| Question waiting on Tayo | "Waiting in Inbox", one muted row. It opens that question in the Inbox. |
| Result | A normal Hull reply in the chat. |
| No project named | Hull asks "Which project?" as a normal reply, with the project names offered as quick answers. It starts no work until one is named. |

Conversational voice is a future mode of this thread and needs its own spec.
