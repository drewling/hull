# Architecture

How Hull fits together. Rules for writing the code live in [RUST.md](RUST.md), which owns them.
Product intent lives in [GOAL.md](../GOAL.md).

## Crates

```
hull-core  <-  hull-store, hull-providers, hull-mcp, hull-voice  <-  hull-runtime  <-  hull-cli  <-  hull-app (library edge only)
```

The graph and the edge rules are in [RUST.md#layering](RUST.md#layering), enforced by
`scripts/check-deps`. The headless `hull` CLI is the `hull-cli` crate
(`crates/cli/src/main.rs`). With the app open, the app serves CLI commands on `hull.sock` in the data dir (`crates/cli/src/remote.rs`) and the CLI forwards to it, so both run one `execute` path on one Runtime. Each crate README says what it owns and where to start.

The macOS Runtime reads named project secrets through `vendor/hull-keychain`, a small crate adapted from GPUI's Apple Keychain module, which keeps GPUI and Metal out of headless tools. Each project has one Keychain item. New project shell commands inherit its values as environment variables. Only the names belong in model context. Literal output masking is a safeguard against accidental echoes. Commands and their children can read, transform or forward values, so only use secrets in trusted projects.

On Windows, the same project-secret boundary uses Credential Manager. Provider and MCP OAuth files use current-user DPAPI through the leaf `hull-dpapi` crate. The app uses Store only in test fixtures; production access goes through Runtime.

## One store, one process

- All operational state is one SQLite file per data dir, owned by `hull-store`. Store is
  synchronous; `hull-runtime` reaches it through `spawn_blocking`.
- One process owns a data dir. A second opener fails on the store lock instead of sharing it.
  Test: `second_process_cannot_open_an_active_store` (store/tests/integration/coordinator.rs).
- Schema 113 is the frozen beta baseline. `Store::open` upgrades a Hull database at or above it
  step by step after copying it, refuses one from a newer Hull, and moves aside one from before
  the baseline; anything unidentified is moved aside too. See RUST.md invariant 9.
- Every conversation (Hull chat, project leads, seats, the CLI) runs the one harness in
  `hull-runtime`. A crash, a quit or an update loses at most the in-flight turn: messages waiting
  for a busy seat are saved, and the next launch delivers them in order.

## Model capacity

`hull-providers` keeps the published limits for its bundled models. Each signed-in route also
records its provider model list. Runtime uses the smaller positive value when both exist, because
an account-specific limit is the value the provider will actually accept. Unknown models use the
recorded provider value when available and otherwise keep the conservative 32,000-token fallback.

The OpenAI subscription catalogue can report a 272,000-token default context alongside a larger
`max_context_window`. For GPT-6.3 Astra, the public API documentation and Hull's bundled catalogue
both specify a 1.05M-token context window and 128K maximum output. Hull records the positive
`max_context_window`. When it is missing, Hull uses the reported account value because it cannot
establish whether the lower number is a default or an account cap. Zero provider limits parse as
missing. Both context and output limits use the smaller positive built-in and account values.
Anthropic's signed-in catalogue supplies `max_input_tokens` and `max_tokens`; the bundled Claude
5.5 entries are 1M and 128K.

On 2026-12-22, 18 OpenAI and 17 Anthropic configured routes shared one saved catalogue per
provider identity. The old OpenAI file listed six models at 272K, including Astra, and three at
500K. Refreshing the same account in an isolated signed build returned **872K for all nine**,
including Astra and Luna. The subscription route sends no explicit reply cap. This leaves
852K after the 20K safety reserve and triggers default automatic compaction at 784,800.
Anthropic returned fourteen models at 1M input and 128K output, and two older models at
200K and 64K. These are account observations, not constants. Unconfigured API-key, OpenRouter
and custom endpoint entitlements could not be verified. They follow the same resolution rule.

Opening the model menu or explicitly refreshing a provider fetches its current list. A complete
list replaces the saved limits. Only matching model and provider identities can update a
reading. A model switch discards the reading until the new model reports usage.

Compaction's usable input is the resolved window less the requested output or reserve, whichever
is larger. It reports the provider window separately from that usable capacity. Sources checked
2026-12-22 are the OpenAI
[models documentation](https://developers.openai.com/api/docs/models/gpt-6.3-astra) and Anthropic
[models overview](https://platform.claude.com/docs/en/models/overview).

Hull starts the summary at 85% of that trigger, on its own task, and the run swaps it in at the next
step boundary after it is ready. The run waits only when the trigger is reached first. An unfinished
summary stays in memory across the seat's runs; Stop, a manual compaction and quitting discard it.

## Busy seats

Everything saved for a running seat joins at its next model request, after the current generation
or tool batch, whoever sent it: Hull chat, a lead, a seat or the user. Several messages arrive
together, in order, once. Only a message the user chose to queue waits for a turn of its own.
Each request between seats is one `tasks` row: sender (`requester_seat`), recipient (`owner`), the
sender's work it was sent for (`parent`), `status` and `reply`. Status is `waiting`, `working`,
`answered`, `failed` or `stopped`, and every change is written in the transaction that causes it
(`requests.rs`). A request stays `waiting` while it has a child that is waiting, working or not yet
delivered, a saved message, a background command or an open question. Restart, Underway and Stop read
this status, and `Runtime::send_owed_replies` delivers every saved answer once,
including after a restart. A correction is an ordinary message with a request of its own.

A foreground shell command does not hold a message back. Once something is waiting, the command
has two seconds to finish, then moves to the background. A command that has run for two minutes
moves the same way with nothing waiting. A background command that exits while the turn that
started it is still running reaches that turn at its next model request; otherwise it wakes the
seat.
Command results, Inbox answers and routine runs are saved messages in the same queue as a
teammate's, so they start, wait and stop the same way. One that cannot start stays queued and is
tried again about a minute later, or sooner after a restart or a change to the model or project.
Stopping the run that was waiting for it still stops it.

A turn that ends with a question to the user, work passed on or a command still running keeps only
the request it was started for open, until a later turn has the result. Every request that joined it
is released to a turn of its own, so no sender waits for work that is not theirs. When requests from
several senders share a turn, `send_message` names the one the work is for in `on_behalf_of`, and
only that request waits for the result.

A text message the user sends a working seat is also answered beside the turn (`side_reply.rs`):
the seat's model gets the plan, the last few messages and what is running, with no tools and one
minute. The message and the answer are then saved in the chat, and the turn reads both at its
next step, waiting there for a reply still being written, so a requested change is still the
turn's to make. If that turn ends first, the queue worker starts one more turn to act on it. If the reply fails or takes too long, the message is read as usual.
Stop, clearing the chat and rewinding discard an unread one.

Any other tool gets 330 seconds to return a result, so a tool that hangs holds messages back for
at most that long. The model is then told the outcome is unknown, the call is never replayed and a
late result is dropped. In `code_mode` each call has its own 330 seconds (an MCP call five minutes),
and one that runs out ends the script with the list of calls that finished, so a script whose slow
calls keep returning can finish. The limit lives in `run_tool` in `tool_dispatch.rs`.

Send and Return steer by default. Settings > General can switch them to Queue, which saves a
separate turn. Command-Return reverses the choice once. A steered message belongs to the seat,
not to one run, so if the turn ends first the next turn reads it at its first request.

A turn ends with one answer, which goes to everyone whose request joined it. Work passed on holds
the turn's first open request, or the joined one `send_message` names in `on_behalf_of`, until the
result resumes it. A finished answer goes out before anything new is read. Whatever arrived while
it was being written gets the next turn at once.
If a reader fails, its saved messages from other seats return to delivery. Stop Seat
removes pending work before cancelling the reader.

Only an explicit interrupt stops the current turn. For an urgent `send_message` to a
project seat, save the instruction and put it ahead of waiting work before cancelling
the original run. Preserve the relative order of the other messages. Words such as
“urgent” have no effect on scheduling.

## GPUI is a viewport

`hull-app` renders projections from `Runtime` and submits intent methods back. It holds no
queue, retry policy or orchestration, and never names `hull_store` types. Selection, scroll and
focus are presentation state and never wake a seat. View rules: [RUST.md#gpui](RUST.md#gpui).
Screens and references: [design/ia.md](design/ia.md). Hull keeps its branded spinner animated by default, static for reduced motion and increased contrast; use toolkit widgets elsewhere.

## Safety invariants

The nine invariants and the test guarding each are in [RUST.md#invariants](RUST.md#invariants).

## Performance budgets

Targets, not measurements. Measure the release app on a recorded host with a real Runtime;
a missing measurement is not a pass, and a miss means investigate, not relabel.

| Metric | Target |
|---|---|
| Cold launch to usable shell | median under 2 s, no observed startup stall |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Scroll at 60 Hz | at most 1% missed frames, no stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Idle UI RSS over a blank AppKit and Metal window, same size and scale | median 64 MiB at 1 seat |
| Extra UI RSS over Runtime | median 128 MiB at 20 active seats; peak 256 MiB at 100-seat render stress |

Idle RSS and idle CPU at 1, 5 and 20 seats: `scripts/measure-seats` (`--app` for the desktop app,
`--check` against its baseline).

Memory while working: `scripts/measure-seats --periods 3` repeats work and idle periods in one
Runtime process and reports peak and settled RSS beside live heap bytes per period, so retained
allocations are told apart from allocator high-water marks; growth that keeps climbing across
periods in both columns is the thing to investigate before calling it a leak. Adding
`--app --app-rounds 200` opens a scratch store, never Application Support, in the signed Dev
`hull-app` (build it with `scripts/ui-capture/dev.sh build`) with each seat holding a finished run
of that many tool replies, and reports the app's peak from launch, its settled median and its child
processes apart. Keep the measurement window visible. Both idle and stream measurements
wait for the first usable shell frame before settling. A startup error or a 90-second wait
without a usable frame fails the measurement. Compare the app's settled figure minus the Runtime's idle figure at the same seat
count with the "Extra UI RSS over Runtime" row, in like units (`ps` reports KiB). `--app-stream N` streams one reply of N deltas through the app's default seat from a loopback
chat-completions server (loopback `http://127.0.0.1:<port>` is accepted for `chat_completions` routes),
sent with the `hull` CLI over `hull.sock`, and reports idle, peak and settled app RSS. The script does
not drive the windowed app's UI. `--app-ui N` instead plays N cycles of seat switching and opening and closing the file preview
(`UI_CYCLE` in the script) through the Dev app's offscreen scenario driver (`scripts/ui-capture/dev.sh shot`, scratch store) and
reports idle, peak and settled app RSS; the app there has no native window, so it is the same Runtime, store and views without
the window server's share.

App rows also report the app's private physical footprint when macOS supplies it. It is diagnostic
context for clean shared mappings; it does not replace the RSS release budget.

Keep only the latest baseline here. Put the measurements for a change in its PR; older ones are in Git history.

On 2026-12-15, signed Dev 1a7f9a3fc measured 125.7 MiB app RSS and a 115 MB physical footprint with one
empty seat, and 124.9 MiB and 114 MB with 600 tool calls of history. No build ran during either sample.
A minimal AppKit and Metal window with no Hull code, the same 1280 × 800 at 2×, measured 84 MiB RSS and
95 MB footprint. It holds the same two 16 MB drawables and about 39 MB of driver-owned GPU memory. Hull
added about 19 MB of footprint: 17 MB of live heap, the rest fonts, metadata and allocator slack. The
window alone exceeds 64 MiB on a Retina display, so the idle budget now counts what Hull adds above it:
about 41 MiB RSS here (#7049).

## GOAL item to modules

Numbers are the requirement numbers in GOAL.md.

| GOAL | Modules |
|---|---|
| 2 MCP | `mcp`, `runtime/project_mcp_config.rs`, `runtime/tool_dispatch/` |
| 3 Providers, selected-route retries, cost | `providers`, `runtime/provider_*.rs`, `store/usage.rs` |
| 4, 5 UI, seats, chat | `app/shell/`, `app/seat_view/`, `app/transcript/`, `runtime/seat_view/` |
| 6, 9 Work, Hull chat, inbox | `runtime/host_conversation/`, `runtime/project_lead.rs`, `store/decision/`, `app/decisions_view/` |
| 7 Routines | `runtime/routines/`, `runtime/routine_scheduler.rs`, `store/routine/` |
| 8 User model | `core/user_model/`, `store/user_model/`, `app/user_model_view/` |
| 10 Away, briefing | `core/away.rs`, `store/away.rs`, `store/briefing/` |
| 11 Restart, idle shutdown | `store/restart_interrupt.rs`, `runtime/lifecycle.rs` |
| 12 Voice | `voice`, `app/voice_capture/`, `core/voice.rs` |
| 13 Light footprint | `scripts/measure-seats`, `mcp` session keys |
| 14 Harness and tools | `runtime/generation_*.rs`, `runtime/tool_dispatch/`, `runtime/project_*.rs`, `runtime/cli/`, `runtime/todo/` |
