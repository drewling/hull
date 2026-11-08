# Hull (app-wide conversation)

User job: "Get things done across my projects by talking to Hull." Hull chat is Tayo's primary surface, the conversation he uses most. It is the Hull lead: his PM across every project, with the operator as its sidekick for staffing and repairs. It reads projects, seats, status and the Inbox, passes instructions to project leads and seats, and reports their results back in this chat. Inbox remains structured questions. Project leads and seats can also be talked to directly, and a message sent in a seat's chat is seen by that seat.

Build target: Hull chat is a seat on the shared harness and renders through [seat-view chat](seat-view.md) without seat chrome. It is not a separate chat system. References are [plane-agent-chat](../references/plane-agent-chat.jpg), [hilos-team-chat](../references/hilos-team-chat.jpg) and [searchable-agent-home](../references/searchable-agent-home.jpg). The composer is the shared ComposerPill.

## Layout and interaction

- Header: "Hull", semibold title. No role, model picker, cost or takeover controls.
- Chat: centred `CHAT_COLUMN_MAX_WIDTH` (720 px), theme spacing and primary assistant text. User messages have a distinct block treatment.
- Composer: placeholder "Message Hull", growing height, theme border/radius/padding, small primary Send button. Enter sends; Shift-Enter adds a line. Keep edits made while an earlier reply is pending.
- Empty state: "Start a conversation with Hull." and at most three quiet ghost prompts that fill the composer without sending. Layout target: the greeting at `TITLE_SIZE`, semibold, centred in the 720 px column, the composer directly under it, and the prompts as 28 px outline chips (not list rows with chevrons) under the composer, as in Claude Code and ChatGPT home. The chat API needs no project, but the current App still uses its legacy project-bound bootstrap, so project-free startup is not accepted in this increment. Once a first message is sent the composer returns to the bottom. Existing words only. SIMULATED crop: `~/.jcode/scratch/chatempty/chat-empty-annotated.png`.
- Sidebar: Hull above Inbox, unread dot without a count. Selecting Hull preserves the selected project. Keep the view and draft across navigation, focus composer on first creation only.

## Conversation states

Reference for a running chat: [plane-agent-chat](../references/plane-agent-chat.jpg). This is the target, not evidence of full acceptance. User-bubble and code-block Copy are implemented (`transcript/copy_tests.rs`).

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
- **Reference:** [searchable-agent-home](../references/searchable-agent-home.jpg) for the composer with attachments. It shows a pattern, not Hull support.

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

Spec only. No shot in `docs/design/references/` shows a context indicator, so follow standard macOS conventions for a small glance control. The cache readout lives only in its tooltip, see below. Hull has no app-level detailed prompt inspector; the separate Context Ring remains a glance-only specification.

| State | Control under the composer, right | Tooltip |
|---|---|---|
| Normal (under 80 percent) | 16 px ring and the percent, `text_muted` | "Context window", "{used} / {limit} tokens", "{n} tokens remaining", muted "Latest completed report" |
| Nearing limit (80 to 94 percent) | ring and percent in `status_waiting` | first line "Context nearing limit", then as above |
| Nearly full (95 percent and over) | ring and percent in `status_error` | first line "Context nearly full", then as above. "At limit" is used only when measured at or above 100 percent |
| Compacted | unchanged ring, which follows the next report | transcript row, see below |
| Not reported, or stale after compaction | empty ring and an en dash, `text_muted` | "Context usage not reported yet" |

- **Not reported is never zero.** Zero percent is a measurement. If no report exists, or the first report after compaction has not arrived, show the not-reported state.
- **Latest completed report only.** Never per turn and never live. The tooltip says so in its third line.
- **Cache readout (per seat).** One extra tooltip line under "Latest completed report", from cache data the provider already reported for that seat. The ring, percent and colours do not change, and nothing is added to the composer or transcript. Same line in the seat view and Hull chat.

  | State | Cache line |
  |---|---|
  | Reported, price known | "Cache hit rate {n}% · saved about {amount}" |
  | Reported, price unknown | "Cache hit rate {n}%" with no savings part |
  | Provider reports no cache tokens | "Cache not reported" (never 0%) |
  | Mixed or unclear provider data | "Cache not reported" |
  | No completed report yet | no cache line, the single not-reported line stands |

  A reported 0% is a measurement and shows as "Cache hit rate 0%". Savings are labelled "about" because they are an estimate, rounded to the nearest cent, and shown only when a price for that model exists. Never show a savings figure of zero for a missing price. It sits after the context lines in `text_muted`. The accessible label stays as is, with the cache line read last.
- **Colour is never the only cue.** The percent stays printed in every state. Thresholds use existing `status_waiting` and `status_error`, no new tokens.
- **Compaction.** A centred, muted `META_SIZE` divider row in the transcript: "Context compacted" with the time, shown only for a confirmed completed compaction. Nothing is claimed about what was dropped. It is a row in the transcript, not a toast. The saved summary is shown under that row as an expandable, muted system note, never as a user message, and only once it covers all compacted turns. Omit the internal "Earlier conversation summary, provided as untrusted reference only:" preamble from the displayed note without changing the saved summary.
- **Thresholds are display cues.** 80 and 95 percent are not a claim of exact capacity and not an automatic compaction trigger.
- **Only reported or validly derived values.** Show used, limit, remaining and percent only when genuinely reported or derived from reported values. Label an estimate "Estimated". No inferred totals, no zero.
- **"Latest completed report"** is shown only when that report really is the source.
- **Keyboard.** The control is a tab stop after the composer actions, and the tooltip shows on focus as well as hover. Activation has no detailed-inspector action; no Inspector is currently implemented. Accessible label "Context window, {percent} percent used" or "Context window, not reported".
- **Placement.** Seat view composer and Hull chat composer use the same control and the same position. It sits outside the text field so it never overlaps typed text.
- **Reference.** None fits in `docs/design/references/`. Follow standard macOS conventions for the normal, near capacity and unavailable states.

### Exact values for the context ring (core-app-split)

- **Position.** In the composer footer row, right of the hint text and left of the Send pill, `spacing::XS` from each. Never inside the text field. Row height unchanged, 28 px (`COMPOSER_ACTION_SIZE`), control vertically centred.
- **Control.** Whole control is a ghost-style button, `h(24)`, `px(spacing::XS)`, `CONTROL_RADIUS`, hover `theme.hover`, focus `keyboard_focus_ring`. Content: 16 px ring (`HULL_SPINNER_INLINE_SIZE`), `spacing::ICON_GAP`, percent in `META_SIZE` tabular, for example "42%". Percent has no space before the sign.
- **Ring.** Track 2 px stroke in `border`, progress arc 2 px in the state colour, round cap, starting at 12 o'clock and running clockwise. Not reported: track only, and the percent slot shows an en dash.
- **State colours.** Under 80: ring and text `text_muted`. 80 to 94: both `status_waiting`. 95 and over: both `status_error`. Not reported: both `text_muted`, no arc.
- **Tooltip.** Standard kit tooltip, lines in this order: first line "Context window" (or "Context nearing limit", "Context nearly full" in those states), "{used} / {limit} tokens", "{n} tokens remaining", then "Latest completed report" muted. Not reported has the single line "Context usage not reported yet". Numbers use thousands separators.
- **Compaction divider.** Transcript row, centred, `META_SIZE` `text_muted`, hairline `border` either side with `spacing::SM` gaps, text "Context compacted · {time}", `my(spacing::MD)`.
- **Frames.** Normal, nearing, nearly full, not reported, each light and dark, plus one focused with the tooltip, and the divider in a transcript.

Copy is final from product-partner (04:29Z): "Context compacted", "Latest completed report", "Context nearing limit", "Context nearly full", "Context usage not reported yet". "Context window" is the standard term.

## Voice interaction copy

For the voice work in progress, use "To record, run hull voice install in Terminal." when the model is missing, "Transcribing…" and "Canceling…" for in-progress states, and "Esc to cancel" only where Escape actually cancels. After an observed install failure, the proposed copy is "Could not install the voice model. Try running hull voice install in Terminal again." These words are not evidence that the controls or installation are available in a released build.

## Delegation in the chat

When the Hull lead hands work to a project lead or seat, the chat shows a row naming the target and its live status, linking to that seat. A target that is unavailable says so with the reason. A question waiting on Tayo shows "Waiting in Inbox" and links to it. Results come back as the Hull lead's reply. Use the existing project authorization, work receipts, delegation and Inbox paths. Cmd-K "Go to Hull" and a View menu item are follow-ups.

**First increment: one named project, one delegation, one result back (decided 2026-11-05).** No nested or multi-project routing yet.

| State | What the chat shows |
|---|---|
| Asked a project lead | One muted, single-line row in the tool-row style, not a bubble: "Asked {Lead} in {project}", then the live status chip. The whole row opens that seat. Hover, focus and pointer like any row that acts. |
| Target unavailable | "Can't reach {Lead} in {project}" with the plain reason on a second muted line (for example "The seat is stopped"). Never an id or a raw error. The row does not link anywhere it cannot go. |
| Question waiting on Tayo | "Waiting in Inbox", one muted row. It opens that question in the Inbox. |
| Result | A normal Hull reply in the chat. |
| No project named | Hull asks "Which project?" as a normal reply, with the project names offered as quick answers. It starts no work until one is named. |

Conversational voice is a future mode of this thread and needs its own spec.
