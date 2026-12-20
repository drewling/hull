# Hull (app-wide conversation)

Job: "Get things done across my projects by talking to Hull." The Hull lead chat: a PM across every project that reads projects, seats, status and the Inbox, hands work to project leads and seats, and reports results here. It is a seat on the shared harness and renders through [seat-view chat](seat-view.md) without seat chrome.
Primary action: Send in the shared composer ("Message Hull"), Enter. Only this composer carries the gradient outline and glow, soft at rest and strong (100px, 30%) while it has focus from typing or a click, with no blue ring; seat and project-lead composers keep a plain grey outline and show a 2px accent outline for keyboard focus only.

## Layout

```text
        chat column, centred, 720 max   (no repeated Hull header)
        user messages as blocks, assistant text primary

        [ Message Hull                                          ]
        [ file chip (when selected)                            ]
        [ +   model chip                    ctx ring  (Send/Stop) ]
```
Empty state with a project: the Hull mark, "What do you want to achieve today?" and the composer, then "Try asking" with three cards (Review priorities, Project overview, Plan next steps; a title and a one-line prompt each) that fill an empty draft without sending and never overwrite typed text; the cards show only once a project has loaded and the draft is empty; after the first message the composer drops to the bottom. Sidebar: Hull sits above Inbox with an unread dot, no count; selecting it keeps the selected project. View and draft survive navigation and restart. The shared composer opens the native picker directly from + for one or more regular files (up to 32 MiB each), with no choice menu or file drop. It treats PNG/JPEG as images and keeps other files as original bytes. A selected file appears as a removable chip. Only explicit Send includes the attachment in the message; a provider may reject the file. Cancel, size validation, picker failure or read failure keeps the previous selection and draft. Keep successful files in picker order. Name each failed file and reason in the single-line toast without Retry. The tooltip and accessible label give the full list when space runs out. Conversational voice needs its own spec.

## States

| State | What shows |
|---|---|
| Loading / load error | Sending disabled; on error "Retry loading", editor disabled. |
| Sending | Stop replaces Send in the same slot; user bubble and muted "Waiting for a reply…". |
| Streaming | Provisional text in primary colour, no cursor block. Follows the tail until the user scrolls up or activates a loaded turn in the left-edge navigator, then a centered "Follow latest" pill sits 12px above the composer. The navigator counts loaded user turns only and uses the seat-view keyboard and preview behavior. Typing stays live, Send disabled. |
| Work plan | When Hull has saved steps, show its shared work plan above the transcript using the seat plan controls; updates refresh the saved plan without collapsing it. Hide an empty plan. |
| Reply | Durable answer replaces provisional text; Copy beneath (shows "Copied" for 1.5 s); inactive completion marks sidebar unread. |
| Error | Draft kept, error plus plain Retry. |
| Copy | User turn: muted Copy icon right. Assistant: after completion only. Code block: header with language and Copy icon, tooltip "Copy". |
| Context ring | Always present between Dictate and Send, also in an empty chat, before the first reply, while idle and in project seat chats; 16 px ring with percentage in a ghost control at the footer right. Unknown shows a dashed ring and "–"; confirmed zero shows an empty solid ring and "0%"; never read unknown as zero. Narrow windows keep the ring and move the number to the tooltip. Hover and keyboard focus show the exact counts, e.g. "10,000 of 200,000 tokens used (5%)", with the same text as the accessible name. See [Context meter](../previews/context-meter-light.png); the popup uses one proportional bar, concise used and remaining figures, and a wrapping secondary window/status/cache line. After reload, show a saved trustworthy reading for the selected model as previous; older rows without a trustworthy total remain unknown. A response with only uncached input says “Usage unknown” and gives that input count with its known window, without a bar. Missing usage and cache breakdowns stay unknown rather than reading zero-filled history as zero. When the total is known but a cache field is missing, the popup says “Cache breakdown: Unknown”. The ring and number use the waiting colour from 80% and the error colour from 95%, matching `composer_pill/chips.rs`. Keyboard focus reuses the Composer focus ring. Switching seat or chat, or selecting a different model, resets the meter to Unknown until that context reports usage; it never carries the previous reading or limit over. When usage is Unknown, the wide tooltip says it is unknown and may show the active model’s catalog context limit when available; it never substitutes a previous response’s limit. |
| Compaction | "Compacting…" tool row; then "Context compacted · {time}" divider; failure shows one inline error with Retry. |
| Voice | Missing model: the microphone stays reachable by Tab and Enter, named "Dictate unavailable: To record, download the voice model in Settings > Input.", and opens Settings > Input; "Transcribing…", "Canceling…", "Esc to cancel" only where Esc cancels. |
| Asked a lead | Muted single-line row "Asked {Lead} in {project}" plus live status chip; opens that seat. |
| Target unavailable | "Can't reach {Lead} in {project}", reason on a second muted line (e.g. "The seat is stopped"), seat link if available. |
| Waiting on you | Show the question and answer controls inline in the conversation. Put asynchronously loaded history and errors after the controls, so they do not shift the answer footer. The full Inbox keeps history above its footer. The Inbox remains the aggregate view; the answer continues the asking work. |
| No project named | Reply "Which project?" with project names as quick answers; no work starts. |
| No projects | Under the empty-state text, show "Add a project folder so Hull has somewhere to work." and a secondary Open folder button. Cmd-O opens the same picker; show picker errors inline. Hide the Try asking cards until a project exists. |
| No projects and no provider | First run: the hull mark, "Welcome to Hull" and "Your AI team, led through one conversation.", then a 720px "Getting started" panel ("A quick guide — you can explore without a project.", neutral outlined Not now at its right) with three numbered rows (01, 02, 03, no checkmarks): "Connect a provider" / "Configure a provider to power conversations." with neutral outlined Connect (the only action: Settings > Providers and back, draft kept), "Talk to Hull" / "Tell your lead what you need; Hull coordinates the team." and "Open a project when you need one" / "Add a folder when your work needs one." Once a route is configured, row 01 reads "Provider configured" / "Send a message to check the connection." and its Connect is hidden (a configured route is not a verified connection, as in Settings > Providers; the frame's "Provider connected" copy is used only if a real verified signal exists). Below the panel, outside it, "Add a project folder so Hull has somewhere to work." with Open folder (Cmd-O, picker errors inline), then the composer: placeholder "Connect a provider to message Hull", Send disabled until a route works, typing never blocked. The mic stays available; the model chip is hidden while the guide owns Connect and returns when the guide ends or a route is configured. Not now hides the panel for this window only and stores nothing; Connect and Open folder stay reachable (the composer's own Connect, seat-view.md No provider, takes over). The panel and the Open folder hint show only while there are no projects and the Hull transcript is empty (adding a folder ends them). Tab order: Connect, Not now, Open folder, composer. |
| First folder added | Stay in Hull chat. Show the project and lead in the sidebar, remove the empty-state line, and keep the Connect row if a provider is still needed. |

## Keys

Enter sends, Shift-Enter newline, Esc stops a running turn (Stop tooltip "Stop" with Esc), Tab includes the selected-file Remove action and Attach file before model controls, then the file-picker Retry after Send when shown, followed by the existing Copy, Retry and ring stops.

Reference: [Cursor chat](../references/mobbin/01-cursor-agent-chat.webp), [Langdock chat](../references/mobbin/04-langdock-agent-chat.webp), [Gemini home](../references/mobbin/15-gemini-agent-home.webp)
