# Hull (app-wide conversation)

Job: "Get things done across my projects by talking to Hull." The Hull lead chat: a PM across every project that reads projects, seats, status and the Inbox, hands work to project leads and seats, and reports results here. It is a seat on the shared harness and renders through [seat-view chat](seat-view.md) without seat chrome.
Primary action: Send in the shared composer ("Message Hull"), Enter.

## Layout

```text
Hull                                   (semibold title, no role, model, cost controls)

        chat column, centred, 720 max
        user messages as blocks, assistant text primary

        [ Message Hull                         ctx ring  (Send/Stop) ]
```
Empty state: "Start a conversation with Hull." centred, composer directly under it, at most three ghost prompt chips below that fill the draft without sending; after the first message the composer drops to the bottom. Sidebar: Hull sits above Inbox with an unread dot, no count; selecting it keeps the selected project. View and draft survive navigation and restart. Attachments and file drop are hidden until Runtime supports them (never a dead control). Conversational voice needs its own spec.

## States

| State | What shows |
|---|---|
| Loading / load error | Real header, sending disabled; on error "Retry loading", editor disabled. |
| Sending | Stop replaces Send in the same slot; user bubble and muted "Waiting for a reply…". |
| Streaming | Provisional text in primary colour, no cursor block. Follows the tail until the user scrolls up, then "Follow latest". Typing stays live, Send disabled. Stop keeps received text with "Run stopped". |
| Reply | Durable answer replaces provisional text; Copy beneath (shows "Copied" for 1.5 s); inactive completion marks sidebar unread. |
| Error | Draft kept, error plus plain Retry. |
| Copy | User turn: muted Copy icon right. Assistant: after completion only. Code block: header with language and Copy icon, tooltip "Copy". |
| Context ring | Status ring at the footer right shows the latest measured response usage. Tooltip names measured tokens, capacity and reported cache hit rate; unavailable values show unknown. Warn and error colours. |
| Compaction | "Compacting…" tool row; then "Context compacted · {time}" divider with expandable muted summary; failure shows one inline error with Retry. |
| Voice | Missing model: "To record, run hull voice install in Terminal."; "Transcribing…", "Canceling…", "Esc to cancel" only where Esc cancels. |
| Asked a lead | Muted single-line row "Asked {Lead} in {project}" plus live status chip; opens that seat. |
| Target unavailable | "Can't reach {Lead} in {project}", reason on a second muted line (e.g. "The seat is stopped"), seat link if available. |
| Waiting on you | Question, requester and blocked work appear under the asking tool row. Inbox choices and custom-answer editor submit here with Cmd-Return. Draft and selection survive scrolling; an unknown outcome keeps the exact answer for explicit Retry. Answered or routed-away questions are read-only. Inbox remains the aggregate. |
| No project named | Reply "Which project?" with project names as quick answers; no work starts. |

## Keys

Enter sends, Shift-Enter newline, Esc stops a running turn (Stop tooltip "Stop" with Esc), Tab reaches Copy and Retry. The context ring exposes a noninteractive accessibility status.

Reference: [Cursor chat](../references/mobbin/01-cursor-agent-chat.webp), [Langdock chat](../references/mobbin/04-langdock-agent-chat.webp), [Gemini home](../references/mobbin/15-gemini-agent-home.webp)
