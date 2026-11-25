# Hull alpha audit: the complete change list

Pinned tree: `4887c8c3a`. Eight areas were audited and each finding was verified independently. Where a reviewer revised a finding, the revised severity and fix are used. Findings the reviewers added are included. Nothing was refuted. Every finding ID appears once below, and duplicates across areas are merged into one item that keeps all their evidence.

---

## 0. Work order (read this first)

This is the order the remaining alpha work is done in, about 11 hours with parallel seats. An item that is not on this list does not start; it goes under "Later" at the end of this section. Deletions come first because they shrink the code, the tests and the builds that everything after them pays for. The lead keeps the status of each item on its row and marks it here in the PR that finishes it.

**Rules that keep the work from looping** (adapted from ArtCraft's agent rules)
1. One item, one PR. Moving code and changing behaviour are separate PRs. Anything else found on the way is one line under "Later", not a detour.
2. Claim an item with a comment on its row before writing code; if you stop, say so there.
3. Premise first: before more than 30 minutes on a bug, reproduce it on the newest main build (check its SHA; old builds, a waiting Keychain prompt and leftover test windows look like hangs). If it doesn't reproduce, close the row.
4. Loop rule: an item that failed twice or has run about an hour with no merge goes to the product owner (dev-design) as three lines (problem, tried, evidence); it decides within 15 minutes: drop, shrink or redefine. Follow it; never park an item silently.
5. Deletion first. A simplification PR removes more lines than it adds. Do not add a layer, a type, a flag or a test file the item does not name. If a fix seems to need a new abstraction, stop and ask the lead.
6. Tests: keep the ones that guard behaviour a plausible change could break; delete the ones that pin removed machinery in the same PR (P2-39). Add none for sign-in.
7. Wait for CI once (`gh pr checks --watch --interval 60`); do not poll. At most two builds per seat at a time.
8. Every open PR carries its state in its description: what is done, what is left, the next action, draft or ready. That is the handover; sessions can be reset at any time.
9. When an item is done, delete its entry from section 3 (Complete change list) in the same change, or right after as a docs edit straight to main. The list only holds open work.

**Wave 1: deletions and the blockers (start now, in parallel)**
| Item | What | Owner |
|---|---|---|
| P2-75 | Revoked lead state, onboarding card, review-link confirmations, appearance submenu | Runtime, App, Cleanup, QA |
| P2-70 | Unknown-outcome and no-replay machinery | Runtime, Store |
| P2-57 | Provider settings: one error and Retry | Cleanup |
| P2-45 | Generation and epoch counters | App |
| P2-20 | StoreError to about 12 variants, with each table deletion | Store |
| P3-19 | Mostly done: explicit routes and picker shipped; remaining journeys need verification | App |
| P1-07 | Mostly done: cited old seams absent; remaining test hooks need removal | Cleanup |
| P1-09 | Away answers like the user (blocker) | Runtime |
| P3-03 | Mostly done: inline answers and scripted continuation exist; verify clean install | App |

**Wave 2: simplify the core under the kept features** (Runtime and Store; App follows each)
P2-17 cancellation and shutdown, then P2-23 and P2-24 and P2-51 (one tool trait, one agent loop, one seat kind), then P2-13 event stream, P2-16 command ids, P2-09 decisions, P2-11 routines, P2-10 seat state, P2-14 and P2-15 (intent API, facade), P3-33 team file in the project folder, then P2-71 missions, slices and pods on top of it, P2-72 (Inbox, Away, Learned, Routines code), P2-73 (seats, chat, providers, tools). Each of these deletes its own tests (P2-39).

**Wave 3: UI matches FigCraft** (App, Cleanup, FigCraft, Design)
Page builds that delete states: Routines, Project Home, Seat header, Providers, Chat, Inbox, Voice. P2-43 shell split (one PR per destination), P2-44 and P2-74 shortcuts and palette (FigCraft draws the palette first), P3-36 (transcript polish with shared animation timing, P3-30), P3-18, P3-20, P3-21, P3-23, P3-24, P3-26, P3-32, P3-34, P3-31 file attach, P3-25 skill install, P3-27 OAuth simplification, P3-28, P3-29. Design reviews each merged build once; it never blocks a merge.

**Wave 4: prove it and ship** (QA, Design, lead)
Startup stall (P1-09 hint: first frame within budget), performance budgets, secrets grep, `hull -p`, voice, smoke.sh, P3-13 screenshots from the release SHA, the downloadable artifact check, the README quick start. The one-time sign-ins and microphone are the user's; everything else is done without them.

**Later (not for alpha unless the lead moves it up):** P2-43 shell split beyond what P3-36 needs (an XL refactor that conflicts with every UI PR in flight), P2-53 work-size limits, P3-35 (folded into P2-72), per-seat footprint tuning beyond the budget, anything new found during the waves.

## 1. Verdict

Hull does what GOAL asks for. It does it with roughly twice the code it needs. Most of the extra code is protective machinery that GOAL.md item 11 rules out for alpha: "At most the turn that was in flight is lost. No crash-proof guarantees."

**What is good.** The crate graph is acyclic and points the right way (`core <- store/providers/mcp/voice <- runtime <- app`). The leaf crates are small and clean. hull-mcp runs on rmcp, and the Provider trait is leaner than jcode's. Production `unwrap` is effectively zero outside app and runtime test-in-src files. There is one process-spawn path, compaction is already a plain summarize, the ripgrep crates are used correctly, and web_fetch has DNS pinning. GPUI entities, gpui-component inputs and buttons, the token ratchet, offscreen capture and the footprint example are all the right base.

**Where the bloat is.**

1. **Store.** It is a DDD event-sourcing system on SQLite: 41 tables, schema v66, about 54 event variants, 106 error variants, CommandId idempotency keys (1,134 references) and revision CAS (1,654 references). Every change is written twice, once to state and once to fat JSON events. Some JSON scans grow with the whole history of a project, and they run on every message, on every chat turn and on every opened transcript.
2. **Runtime.** It carries a write-ahead effect ledger (three SQLite transactions per tool call), startup reconciliation, cancellation that persists before it signals, an idle state machine, seat-control custody, source-hash pins, and a 34-variant tool enum with a 760-line if/else dispatcher.
3. **App.** A 14K-LOC `runtime_data` layer re-implements orchestration: it picks run IDs, races broadcasts, runs its own wake loop, and polls durable event cursors to refresh a sidebar. AppShell is a god object with about 86 fields. The keymap is a parallel action system built on about 60 raw key-string comparisons. Widgets that gpui-component 0.8.0 already ships are hand-built.
4. **Process.** 38% of commits touch `missions/`. One PROGRESS file has 1,296 commits. AGENTS.md reads as a team operations manual. None of its Rust rules are enforced, and the tree breaks all of them.

**Direct GOAL breaches.**

- Hull chat is a separate, text-only chat system (GOAL 9).
- The app launches into Project home, not Hull chat, and it never restores the last screen (GOAL 9 and 11).
- There is no first-run path.
- Questions can only be answered in a separate Inbox.
- Per-seat cost is not wired, and the default models have no price (GOAL 3 and 14).
- There is no OpenAI-compatible adapter (GOAL 3).
- MCP stdio servers start with an empty PATH, so npx and uvx configs fail.

**Release blockers outside code quality.**

- The schema-reset check probes a table that was dropped, so the next schema bump locks every install out.
- The app is signed with an Apple Development identity and is not notarised, so Gatekeeper blocks it on other Macs.

### LOC per crate (total, including tests)

| Crate / area | Today | Alpha target | What mainly changes |
|---|---:|---:|---|
| hull-runtime | 69,630 | ~22,000 | Delete the effect ledger, reconciliation, idle machine and seat control. Use one Tool trait and one turn loop. Move the CLI and voice out. |
| hull-store | 35,137 | ~10,000 | Go from 41 tables to about 19 plain tables, with no fat event journal, CommandId or revision CAS |
| hull-app | 71,739 | ~42,000 | Thin Workspace shell, GPUI actions, a global theme, gpui-component widgets, no cursor or epoch machinery |
| hull-providers | 9,515 | ~7,000 | Shared OAuth helpers, one model catalog, plain error messages, plus one OpenAI-compatible adapter |
| hull-core | ~7,300 | ~4,000 | Voice and formatting move out, speculative variants deleted, one time library |
| hull-mcp | 1,050 | ~1,000 | Concurrent calls, a smaller session key, a tolerant config |
| hull-voice + vendored sherpa | 930 + 3,698 | ~1,600 + ~400 | Plain transcribe function, behind a `voice` feature, fork trimmed to macOS |
| **Workspace** | **195,284** | **~90-110K** | Production code goes from about 110K to about 70-75K. Tests go from about 85K to about 35K. |
| Markdown docs (maintained) | 4,060 lines | ~1,400 lines | About 9 docs. `missions/`, ADRs, research, qa, PROVENANCE, CONVENTIONS, PRODUCT and GOAL-V2 are deleted. |

The plan rewrites one crate: hull-store, one table group at a time behind the Runtime API. It refactors everything else. Since alpha has no migrations, fresh data is allowed. That is what makes a store replacement cheap.

---

## 2. Target architecture for alpha

### Crates and dependency direction

```
hull-core      ids, messages, domain records, pure validation      (~3K prod)  no IO, UI, device or provider code
hull-store     ~19 plain tables, one Mutex<Connection>, WAL         (~8K prod)  sync; no project-file IO
hull-providers adapters (Anthropic, OpenAI Responses, OpenAI-compat), auth + Keychain,
               model catalog, fallback classification              (~5K prod)
hull-mcp       rmcp sessions shared across seats                    (~1K)
hull-voice     local Parakeet transcribe and model install (feature "transcribe", used behind the app's "voice")
hull-runtime   the harness: agent_loop, tools/, prompt+compaction, hooks/skills/commands,
               scheduler, away+briefing, user-model rewrite, web    (~16K prod + ~6K tests)
hull-cli       `hull -p`, `hull run`, `hull auth`, `hull init`, used subcommands (~3K)
hull-app       GPUI Workspace shell + one Entity per destination    (~30K prod)
(optional) hull-ui  theme tokens + shared components, like zed/crates/ui  (~3K)
```

The rule for surfaces: hull-cli and hull-app depend only on hull-runtime's public API and on hull-core DTOs. Neither may name a hull_store type, including through re-exports.

### Runtime modules (target)

- `agent_loop.rs`, about 1.2K LOC. One loop: build the prompt, maybe compact, stream the provider (falling back on rate limit, transient error or max tokens), run tools, append to the transcript, repeat until there are no tool calls or the turn limit is reached. `turn_loop.rs` is kept as it is.
- `tools/`: one file per tool family behind `RuntimeTool { name, schema, scope: Host|Project|ProjectLead, execute }`. Dispatch is at most 150 LOC.
- `prompt.rs`, `compaction.rs`, `hooks.rs` (pure decisions) and a small `hook_runtime.rs`. Skills and commands live here, and so does slash-command expansion, so every surface gets it.
- `scheduler.rs`: one task that admits due routines, dispatches tasks whose `wake_at` has passed, and derives idle state.
- `runs.rs`: ActiveRun `{ token, owner, project, done }`, a per-seat busy set, and a TaskTracker for shutdown.
- `fallback.rs` (or it lives in providers), `seat_messages.rs`, `user_model.rs` (profile rewrite), `away.rs` and `briefing.rs`.
- `lib.rs` only declares modules and exposes the facade, at about 150 LOC.

### Store tables (about 19)

`projects(root NOT NULL)`, `pods`, `seats` (model, max_turns, working_dir, lifecycle, last_active_at, todo_json, context_start_seq), `missions`, `slices`, `tasks` (state queued|claimed|running|blocked|done|cancelled, owner_seat, handed_off_from, done_condition, outcome, evidence_json, accepted_at, wake_at, routine_id), `runs` (state running|done|failed|cancelled|interrupted, model, attempt integer, started_at, ended_at, routine_id, error), `messages` (run_id, seq, seat_id, created_at, json), `pending_messages`, `usage` (real columns), `decisions` (one mutable row each, with routed_to_seat), `routines` (next_due_at), `away_intervals` plus a `settings` singleton, `user_profile` plus optional history, `user_evidence`, `activity` (IDs and a short summary only), `drafts`, and `portable_definitions`. Each `CREATE TABLE` carries a `-- GOAL n` comment.

### Data flow

```
view action -> Runtime intent method (send_to_seat, start_work, answer_decision, set_away ...)
   -> runtime picks IDs -> agent_loop / store (spawn_blocking)
   -> RunHandle (mpsc deltas for that run)  +  one broadcast<RuntimeEvent> for coarse invalidation
   -> app Entity models (ProjectModel, SeatModel, InboxModel) re-read snapshots -> cx.notify
On Lagged: re-read the snapshot. On restart: one UPDATE marks running runs interrupted and
appends a synthetic "interrupted, outcome unknown" tool_result for any unmatched tool_use.
```

Each surface owns one tokio runtime. The app keeps `runtime_host.rs`, as Zed does with `gpui_tokio`. The CLI uses `#[tokio::main]`. The runtime spawns its scheduler on the handle it is given.

### Invariants that must survive every deletion

1. File edits and patches reject files changed since the authorized read. Mutation serialization uses one shared synchronous mutex inside blocking store work; no mutex is held across `.await`.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically. Fallback only retries an attempt that dispatched no tool.
4. Secrets never reach transcripts, logs, error text or headers.
5. File tools are unrestricted by default. When the planned project-folder limit is implemented, it must reject escapes outside the selected project root, including through symlinks.
6. Agent-supplied URLs and paths shown in the Inbox are sanitised and confirmed before they are opened.

---

## 3. Complete change list

Format for each item: **ID**, severity, kind, effort. Then the source findings it merges, the evidence, the fix, and its dependencies. Effort scale: S (hours to 1 day), M (2 to 4 days), L (1 to 2 weeks), XL (more than 2 weeks).

### Phase 0: freeze, rules and cheap blockers

Do these first. Most are small, and several stop real damage now.

### Phase 1: delete dead, reversed and test-only code

These are small, low-risk PRs. Each one deletes its tests in the same PR.

**P1-07 Test-only files, seams and ticket names out of production**, medium, fix, M
- Merges: RT-22, RT-23, TC-16, TC-18, TC-24, APP-20, PRV-11.
- Evidence: On main `c72558e3`, the cited paths `src/host_config/provider_routes/acceptance.rs`, `src/fallback_shutdown_regression.rs`, `app_tool_flow.rs`, `bootstrap/fixtures.rs`, `cli/pipe_foreground_tests.rs`, `project_event_subscription.rs` and `tests/user_model_learning.rs` are absent. `RuntimeInner` has no cited test fields; `RuntimeHostData` has no `#[cfg(test)]` fields. The cited `shell.rs:55` location for `PROJECT_PAGE_SIZE` is stale; the live test-mode override remains at `crates/app/src/sidebar/projects.rs:7` (2 in tests, 500 in production). Provider seams are absent: `openai_siwc.rs` has no disable-env read or `with_store`; `shared.rs` has no `task_local!` (#3317 moved the OpenAI test store into `tests.rs`, and #3321 moved Anthropic OAuth test support). The user-model eval is now `crates/runtime/evals/user_model_predicts_held_out_answers.rs`; the listed ticket identifiers and App `*_for_test` definitions are absent from code. On current main `6a8f26ed6e3a432a6d09d61bd3334bf4578195b5`, `RuntimeProjectData.root_recovery_test_gate` and App/runtime `*_for_test` definitions are absent. `AppLaunch.fixture` and `AppShell.capture_mode` remain behind `#[cfg(test)]` (`crates/app/src/launch.rs:17-18`, `crates/app/src/shell.rs:142-143`); the project-home wait in `crates/app/src/shell/project_events.rs:88-89` is also `#[cfg(test)]`. These are not production hooks; the source-level fixture plumbing remains an open cleanup candidate, with no production deletion claimed.
- Boundary: This corrects stale snapshot evidence only; remaining test-only seams and the P2-36 dependency stay in scope.
- How: Move remaining test-only files/seams to `tests.rs`, `tests/*.rs` or `test_support.rs`; replace remaining hooks with public-API tests using ScriptedProvider (P2-36).
- Depends on: P2-36 for the hook rewrites.

**P1-09 Away: the app answers ordinary questions as the user would**, blocker, build, M
- Evidence: Away routing records automatic answers through `ask_user.rs` and `tools/away_decision.rs`; task-backed, project-chat and project-free Host continuation have scripted Runtime coverage. A Host PreToolUse hook that changes answer arguments fails closed because its effective input is not durably bound to the answer transaction. Real-account automatic answering and continuation remain unverified.
- How: while Away, route waiting questions to the lead that asked (or Hull lead) with bounded, labelled, untrusted profile context; record the answer and basis and ensure every accepted source resumes or reaches an explicit terminal state. Ordinary and low-risk are prompt guidance, not a decision-kind permission gate. The return briefing lists decisions and basis. Reuse existing seams; no new subsystem.
- Accept: with Away on, questions from task-backed, project-chat/no-task and Host sources are answered and continued once, with no exactly-once bookkeeping, and the briefing shows decision and basis; Away off still waits in the Inbox.
- Historical overlap investigation ([#3318](https://github.com/tayoonabule/hull/issues/3318)): prior scratch-gated reports on `5297aac0` remain preserved in the issue. Exact current main commit `7da07ea4addec9484ca344de8fd607855c992d04` passed Rust CI [44628874355](https://github.com/tayoonabule/hull/actions/runs/44628874355); the synthetic test `competing_automatic_claims_for_one_question_produce_one_continuation` races two Store claims for one question, retains one pending winner, then drains/reopens Runtime and verifies one WakeId and one continuation. PR #3633 is test-only; its `OwnerBusy` synchronization does not add production retry. Per the owner decision, #3318 was closed as not reproducible on current code and old history is not an alpha blocker. This test does not replay the original scratch scenario or establish its root cause or possible model-side effects; real-account Away behavior and remaining P1-09 acceptance are unverified.

### Phase 2: rewrite and collapse

#### 2a. Store hot paths and store replacement

**P2-09 Decisions: one mutable row per question**, high, rewrite, L
- Merges: STORE-08, ARCH-19.
- Evidence: one mutable `decisions` row retains `snapshot_json` and indexed state/holder projections; history uses activity rows. Route changes retain an expected revision, while answers validate the current state, holder and option and retain an exact retry receipt.
- How: `decisions(...)` with `routed_to_seat`. Escalation is an in-place update (GOAL.md:38 escalation is kept). Answering sets the answer and the asker task's `wake_at`. History comes from activity rows and `before_id` paging. Delete the snapshots and the inbox, history and outbox cursors. Store target about 500-800 LOC.
- Boundary: main uses one `decisions` row with `snapshot_json` (`store/src/current_schema.sql:1-12`) and activity rows, but retains revision-pinned commands and the JSON snapshot; preserve answer validation and continuation while simplifying storage.
- Depends on: the event-journal foundation (old P2-04, shipped via #3177, #3220 and #3261; the compact activity log remains). Its literal performance acceptance, 50k-event loads under 20 ms, is still unverified and stays unchecked.
- Also (from P2-58): one draft per decision, cleared on accepted answer; no pending mirror copy. Keep the unsent-answer protection. An unknown-outcome answer is never replayed automatically; an explicit, warned, user-chosen retry of the same committed command is allowed (answer path: `inline_unknown_answer_keeps_draft_and_retries_the_same_committed_command`).

**P2-10 Seat state as columns**, medium, simplify, M
- Merges: STORE-11.
- Evidence: seat model, turn limit, working directory and todo state live on `seats`. Model selection retains current and pending JSON plus a revision; only a failed pending selection needs a durable outcome, while earlier stored outcome values remain readable.
- How: simplify remaining seat state without changing existing data or the visible current, next-turn and failed model behavior.
- Boundary: preserve pending-model behavior and turn-admission consistency.
- Depends on: the event-journal foundation (old P2-04, shipped via #3177, #3220 and #3261; the compact activity log remains). Its literal performance acceptance, 50k-event loads under 20 ms, is still unverified and stays unchecked.

**P2-11 Routines and the scheduler: one flat table and one loop owned by the runtime**, high, simplify, L
- Merges: RT-25, STORE-12, STORE-13, ARCH-07, ARCH-18.
- Evidence: routine occurrence and wake tables retain multiple dispositions, retry state and three `json_extract` indexes. Three loops remain: App `wake_consumer.rs`, the CLI foreground wake scan and the Runtime routine scheduler. The public backoff policy remains.
- How: use `routines(id, project_id, seat_id, prompt, schedule, tz, paused, next_due_at, last_run_id, deleted_at)` plus `runs.routine_id`. One runtime scheduler started by `Runtime::start` on the handle it is given, driven by Notify plus `sleep_until`. On each tick, in one transaction: create a task for each due routine (missed occurrences collapse into one run), advance `next_due_at`, dispatch tasks whose `wake_at` has passed, and compute "due" seats with one query. Wake context becomes `pending_messages`. Keep the DST rules. Delete `wake_intents`, `occurrence_*`, `wake_consumer.rs`, the CLI loop and the public backoff API. About 900 LOC runtime and about 500 store.
- Depends on: P2-13.

**P2-13 Event delivery: one runtime event stream, no durable cursors in the UI**, high, simplify, L
- Merges: RT-15, STORE-21, APP-12, ARCH-10, ARCH-M4.
- Evidence: `RuntimeChange` is the coarse data/run broadcast (`runtime/src/lib.rs:308-315,442`); App shell and sidebar consumers re-read snapshots after a lagged receiver (`app/src/shell/run_changes.rs:12-40`, `app/src/sidebar/projects.rs:191-215`). The current `crates/` tree has no `EventCursor`, `ProjectEventSubscription`, `ProjectListEventSubscription` or `project_list_events` symbols. `ProvisionalOutput.context_usage` resets stale usage at response boundaries and reports completed response usage (`runtime/src/lib.rs:256-280`, `runtime/src/provider_stream.rs:126-134,344-369`); App applies these updates (`app/src/transcript.rs:849-850`). `SeatMessageDelivery::Submitted` and `SeatMessageDelivery::Queued` each expose distinct started and completion receivers; `wait_for_completion` propagates admission, generation and completion-observation failures (`runtime/src/seat_view/message.rs:42-83`). `RunAdmitted` and `ToolActivityRegistry` remain separate paths (`runtime/src/lib.rs:285-286,352-354`; `runtime/src/tool_activity.rs:197-201).
- How: Have `send_to_seat` and `start_work` return a `RunHandle` with an mpsc of that run's deltas. Keep one coarse `RuntimeChange` broadcast for snapshot invalidation; on `Lagged`, re-read the snapshot. Replace admission, provisional-output and tool-activity streams only when the per-run handle preserves their current admission, cancellation, no-replay, live-text and tool-activity behavior, response-scoped `context_usage` resets and updates, and the distinct started/admission and completion/error outcomes for both submitted and queued sends. Remove only Store-backed event-cursor polling; keep GOAL 20 continuation cursors, transcript/decision-history paging and App consumers that re-read snapshots.
- Boundary: app still consumes `subscribe_run_admitted` and queued `SeatMessageDelivery::Queued.started`; no per-intent stream replaces the admission broadcast in main.
- Depends on: P2-14.

**P2-14 Intent-level Runtime API; the app stops orchestrating**, high, rewrite, L
- Merges: APP-02, ARCH-09, APP-M02, APP-M05.
- Evidence: `runtime_data` is 14,154 LOC. `runtime_data/bootstrap/seat_message.rs` spawns message delivery and races `subscribe_run_admitted` against completion with a multi-field filter; `runtime_data/bootstrap.rs:550-712` handles work-start dispatch. `ProjectRuntimeContexts` (`runtime_data/bootstrap/project_contexts.rs`) stores project contexts and a separate recovery-issues map. `read_admission.rs` (210) is a 4-slot gate that doubles as drain-on-shutdown. Dropping a gpui Task does not cancel the tokio read (`transcript.rs:11-19`). App and CLI still prepare project messages before the shared Runtime send intent.
- How: each surface keeps one tokio host (the app's `runtime_host.rs`, like `zed/gpui_tokio`). `Runtime::start(handle, data_dir)` provides intent methods (`send_to_seat`, `start_work`, `answer_decision`, `set_away`, ...), and the runtime picks IDs and owns the multi-project host. Wrap `executor.spawn` in an AbortOnDrop JoinHandle (about 15 LOC). Replace `read_admission` with a TaskTracker. Move slash-command expansion into the runtime send path. App ProjectModel, SeatModel and InboxModel are gpui Entities. Target `runtime_data` about 3-4K LOC.
- Boundary: app `runtime_data` still races admission with completion; Runtime has no per-intent handle/pop-to-active barrier.
- Depends on: P2-17.

**P2-15 The Runtime facade stops leaking Store**, medium, fix, M
- Merges: APP-03, ARCH-12.
- Evidence: `runtime/src/lib.rs:171-190` re-exports Store, StoreError, CommitReceipt and about 80 Input, Page and Cursor types. The app matches StoreError at `runtime_data/decisions.rs:29-42`, `:268-276` and `bootstrap.rs:875`. App tests open Store directly (`project_events.rs:57`, `new_work.rs:1111,1276`, `todo.rs:66`, `app_tool_flow.rs:314`).
- How: add `RuntimeError::kind() -> {NotFound, Conflict, Unauthorized, Unavailable, Invalid}` and DTOs. Drop the store re-exports. Provide `hull_runtime::test_support::open_temp_runtime()` behind a feature. Add a CI deny list for `hull_runtime::Store\b|StoreError|DecisionInboxCursor|EventCursor` in crates/app.
- Depends on: P2-14.

**P2-16 CommandId and revision CAS only where a user edit can race**, medium, simplify, M
- Merges: RT-09, STORE-18.
- Evidence: Many commands still carry identifiers or revisions even when their Store transaction ignores the identifier. Project rename/archive, seat rename and work-input pinning no longer carry inert command IDs; work-input revision checking remains because a user edit can race a pending save. The legitimate ID uses include routine occurrence uniqueness and the app's pending routine command.
- How: mint a CommandId once in the app only for user commands held across a pending state (routine create and run-now, decision answer, seat message). Do read-modify-write inside one Store transaction. Keep CAS for drafts, routine edits and the profile, each with a comment naming the race. Use plain keyset paging. About -1.4K LOC.
- Depends on: the event-journal foundation (old P2-04, shipped via #3177, #3220 and #3261; the compact activity log remains). Its literal performance acceptance, 50k-event loads under 20 ms, is still unverified and stays unchecked.
- Also (from P2-60): composer clears on accepted send; a failed send restores the text; text typed after the send started is never wiped.
- Update (24 Nov): with P2-70 (no-replay machinery removed) a CommandId exists only to stop a double-click race on a user edit, never to dedupe replays.

**P2-17 Cancellation and shutdown: one token per run, one TaskTracker**, high, simplify, M
- Merges: RT-06, RT-16, ARCH-13.
- Evidence: `begin_public_operation` has 80 call sites in `crates/runtime/src`. `project_context_registration_gates` is a Weak map of per-project single-flight gates, and its test-only contention hook (`host_config/project_context.rs`) makes the duplicate-MCP-child test deterministic. `QueuedSeatMessages` keeps a per-seat worker flag.
- How: `ActiveRun { token, owner, project, done }`. `cancel` calls `token.cancel()` and awaits `done`, and the loop persists the terminal state once. Wrap only generate, the seat-message worker and the scheduler in a `tokio_util` TaskTracker, then on shutdown close it, wait, and drop the last `Arc<Store>`. Store calls become `spawn_blocking`. Keep a per-seat busy set. Delete StoreWorkerPool, obsolete reservations and `fallback_shutdown_regression.rs`; preserve public-operation admission and per-project single-flight wherever behavior tests require shutdown or duplicate-child safety. Remove test hooks only when their behavior remains deterministically covered. About -800 LOC.
- Boundary: delivered are `ActiveRun { cancellation, owner, project, done }`, a `cancel()` that cancels and awaits `done`, one `TaskTracker` holding admitted public operations and detached turns that shutdown closes and waits on, and one `CancellationToken` that stops the scheduler and its profile rewrite. RunReservation, CancelWaiterGuard, the admission gate, StoreWorkerPool and `fallback_shutdown_regression.rs` are gone. Open: the 86 per-method admissions (removing them would let new reads run during Drain instead of being rejected, a product decision). Project-context registrations keep per-project single-flight to prevent duplicate MCP children; a Notify reservation with RAII release avoids holding an async mutex across Store and MCP awaits.
- Depends on: none.
- Also: keep retries that protect durable delivery; remove retries that only wrap one call with no durable effect. No automatic retry of unknown-outcome calls; an explicit, warned, user-chosen retry is a separate invocation and is not implied for every tool call. A refusal-held Hull row is not resumed or retried.
**P2-20 StoreError down to about 12 variants**, medium, simplify, M
- Merges: STORE-20.
- Evidence: `lib.rs:163-410` has 106 variants with slice jargon ("W2a work intent", "owner fence is stale"). The runtime matches individual variants (`ask_user.rs:414`, `team_composition/reads.rs:185,304`).
- How: shrink the enum alongside each table-group deletion, update the runtime matchers in the same PR, and finish at NotFound, Conflict, Invalid, Busy, AlreadyRunning, SchemaMismatch, SqliteTooOld, Sqlite, Io, Serde, Poisoned and Caused. Add a CI count of 15 or fewer.
- Boundary: the live enum and Runtime error matches remain; do not collapse them without preserving public error classification.
- Depends on: the event-journal foundation (old P2-04, shipped via #3177, #3220 and #3261; the compact activity log remains). Its literal performance acceptance, 50k-event loads under 20 ms, is still unverified and stays unchecked.

#### 2b. Harness engine

**P2-23 One Tool trait, one short dispatcher, and simpler read-before-edit**, high, rewrite, L
- Merges: RT-04, RT-10, RT-M01.
- Evidence: ToolBackend (`tools.rs:213`) has 34 variants, and `dispatch_tool` (`tool_dispatch.rs:110-870`) is a 760-line else-if chain with two allows, so adding one tool touches 7 files. Authorization (MCP project scope `:302-316`, lead-only team tools `:422-444`) lives in that chain. Read receipts are one-shot and only valid for the next round (`project_edit.rs:21-60`, page-scoped `:29,188-206`). The edit tool streams page-scoped replacements through its own line-ending engine (`:382-705`, 864 LOC).
- How: `RuntimeTool { name, schema, execute(ctx, args) }`, with one file per tool family under `tools/`. Invocation context supplies project, root and target data; it never authorizes by caller role. Dispatch runs pre-hooks, executes, runs post-hooks and appends the result, in at most 150 LOC. MCP resolves its configured server from the selected project. Read-before-edit becomes `HashMap<(SeatId, PathBuf), ContentHash>` set on read (a paged read records the whole-file hash) and on write. An edit fails with "file changed since you read it" when the hash differs. Edit reads the whole file under the cap, does an exact unique match with one normalized fallback, applies the dominant line ending, and writes atomically (about 250 LOC). All tools together come to about 5K LOC. Add an AGENTS rule: "a tool is one file plus one registration line".
- Boundary: the dispatcher remains about 712 lines with live authorization, hook and effect checks; paged reads authorize only seen pages, so revisit the rewrite with P2-14.
- Depends on: none.
- Also (from P2-59): one web search path with a clear error; provider refusal stays a refusal, not a fallback.
**P2-57 Provider settings: direct config save with one Retry**, medium, simplify, M
- Evidence: provider settings currently model a configuration write with pending, partial-recovery, unknown-outcome and recovery-notice states.
- How: Save writes the selected configuration. On failure, show one error and Retry; Retry performs a new write. Remove the pending, partial-recovery, unknown-outcome, recovery-notice and unconfirmed-write disabled-state machinery and their tests. Keep credential handling. Provider refusals are never retried.
- Accept: a failed Save shows one error and an actionable Retry that writes again. No pending, partial-recovery, unknown-outcome or recovery-notice state remains. Provider refusals are not retried.

**P2-51 One seat kind and one common tool set**, high, simplify, M
- Current evidence: host, project lead and worker use the shared generation loop. The Hull catalog exposes targeted project file and shell schemas, and dispatch accepts an explicit project ID. `requires_project_lead` and `active_project_lead_matches` are absent. Runtime tests cover a project worker answering a Host question and a seat-held decision while Away; broader catalog parity and the optional path limit still need the acceptance below.
- Boundary: preserve run ownership, project targets, and authorization while unifying seats. The active-work tool bounds returned rows, not database work: running-first ordering can scan and sort project candidates with the existing indexes. Preserve ordering and do not reset the schema or add an index on startup to mask this limitation.
- How: Hull chat, the designated project seat and workers are one seat kind with one tool catalog and dispatcher. Remove `requires_project_lead`, lead-based schema filtering and dispatch denial, `active_project_lead_matches`, and lead-authorized team command/query APIs. Replace them with run-owner-validated commands and queries, retaining transactional project membership and target checks. Put project listing, cross-project messaging and decision answers in the common tool catalog; remove the Hull-only answer check. Context supplies project, root, configured MCP/provider routes and decision IDs as data, not role permission. Keep the default lead prompt and recipient routing for proactive coordination, but neither grants extra authority. Keep seat labels as identity and UX.
- Scope and safety: Host project listing and cross-project messaging have no inherent role restriction; make them common tools with explicit project and seat targets. Project file, shell and MCP capabilities are also common; select the target project/root/server from invocation data for any seat. The owner-directed "Limit file tools to project folders" setting is a planned optional control, not implemented by this slice. It is intended to default off for every seat: off permits ordinary paths available to Hull's OS user, while on requires a selected project and rejects traversal or symlink escapes from its canonical root. The setting does not control `@file`, shell, MCP, commands or skills; shell keeps the existing app OS identity. Keep provider credentials in Runtime and never return them to tools or transcripts. The profile is a relevance and privacy choice, not a capability gate; offer the same bounded, labelled, untrusted user context to any seat when relevant, or omit it by user choice. Every seat can use the Away-answer tool; keep the global Away setting and Store checks for the open decision, revision, option and continuation. "Ordinary, low-risk" remains prompt guidance, not a role gate. GOAL 20 still needs cursor continuation for bounded `project.grep`, `project.glob` and `project.list_dir` results; the P2-51 path scan disclosure does not add cursors.
- Accept: Public Runtime tests show Hull chat, a designated project seat and a non-designated worker receive and invoke the same team, project-list, cross-project messaging, file/shell/MCP and answer tools. Verify file tools allow ordinary OS-user paths when the project-folder limit is off and reject root, traversal and symlink escapes for every seat when it is on; verify the setting does not change `@file`, shell, MCP, commands or skills. Verify project/root/server targets resolve from context and credentials never appear in tool output or transcripts. Away off rejects automatic answers; Away on lets any seat answer a valid open decision and resumes its continuation once. Store rejects wrong run owners and invalid project/decision targets without designation checks.
- Restriction acceptance: retain Away, live-run, exact-call and scope checks. Verify invalid targets and forged calls fail without mutation; worker answers of Host and seat-held project decisions have Runtime coverage.
- Follow-up: Implement the default-off preference and common dispatcher path gate in a focused PR. Keep P2-51 open until tests prove both off/on semantics across every seat; release acceptance includes this follow-up.
- Order: Consolidate Store commands and reads first, retaining run-owner and project-target validation; unify Runtime tools and replace role-gate tests second; then make profile context a relevance/privacy choice. Keep the default lead prompt and routing as preferences. This supersedes P2-23's caller-role scopes. No authorization framework is needed.

**P2-53 Remove or justify unsupported work-size limits**, medium, fix, S-M
- Evidence: `core/src/todo.rs` and `store/src/todo.rs` cap serialized plans at 1,000,000 bytes; shared `todo` reads return the whole stored plan with its revision but no continuation (`runtime/src/todo.rs`); Store reads and the App materialize the whole plan. The former 64 KiB project-seat oversight prefix was removed in #3547. PR #3744 removes the 32-reference count cap from work completion and cancellation; the 64 KiB serialized-outcome and 1 MiB attached-evidence byte bounds remain (`runtime/src/tools/work_outcome.rs`, `store/src/work_outcome.rs`). Store 299/299, Runtime 709/709, Clippy and `scripts/check --fast` passed on the PR head. The tool schema discloses the byte limits, but offers no continuation for a rejected outcome. The former 10,000-project decision cap has been removed. No product rationale for the remaining exact limits was found; GOAL 20 prohibits hidden work ceilings.
- How: trace actual callers and remove unsupported limits, or expose a real resource bound with a continuation path where applicable; retain authorization and bounded memory. Do not treat a stale method name as a role gate.
- Accept: public tests exercise authorized work above the former limits without silent truncation, or demonstrate a disclosed real resource failure; wrong-project and wrong-owner access remains rejected.

**P2-24 One agent loop; lib.rs back to a facade**, high, rewrite, L
- Merges: RT-05, ARCH-14, RT-M02.
- Evidence: host, project seat and wake paths call `generate_operation` and `generate_inner`; there is one generation loop. `GenerateInnerInput` still carries the request and lifecycle machinery, and `lib.rs` still defines `RuntimeInner`. Fallback lives in `generation_inner/fallback.rs`.
- How: `TurnRequest { seat, project, messages, route_plan, tools_enabled }`, `agent_loop.rs` (about 1.2K LOC) and `fallback.rs` (about 150). Keep `turn_loop.rs` and QueuedSeatMessages (GOAL 5). `lib.rs` keeps the facade only (about 150 LOC), with `runs.rs` and `seat_messages.rs` split out. The engine core is about 2.5K LOC.
- Depends on: P2-17, P2-16.

- Depends on: none.

#### 2c. Tests

**P2-39 Delete the tests that pin removed machinery, in the same PR as the machinery**, high, delete, L
- Merges: RT-24, STORE-26, APP-21, TC-15.
- Evidence: runtime has about 31.5K test LOC across 9 binaries, with 91 names about uncertain, reconcile, replay or admission. Store has 10,661 test LOC and 152 tests, including 10,001-event and 1 MB replay tests and `transaction_replay.rs` (430). App has about 32K test LOC (`routines_view/tests.rs` 889, `wake_consumer/tests.rs` 792, `project_events/tests.rs` 737). In total 83 test names guard admission, cursor or revision behaviour.
- How: this is a sequencing rule, not a keyword purge. Each Phase 1 and 2 PR deletes its own pinning tests. Keep outcome tests: a run completes, cancel stops work, restart marks the run interrupted (nothing resumes by itself), an answered decision resumes work, single-instance, fallback on 429, compaction, read-before-edit, hook veto, routine wake and pipe mode. Move inline test modules over 150 lines into sibling `tests.rs` files. Targets: runtime about 6K, store about 2K, app about 10K test LOC.
- Depends on: each machinery item.

#### 2d. App architecture

**P2-43 Shell becomes a thin Workspace with one Entity per destination, organised by feature**, high, split, XL
- Merges: APP-01, APP-23, ARCH-24.
- Evidence: The command palette (`palette.rs`), the Away view (`away.rs`) and the sidebar (`sidebar.rs`, `sidebar/`) are Entities. AppShell still holds seat selection, the roster keyboard state (`rail_index`, `selected_index`, focus targets) and mirrors it into the sidebar after each change (`shell/sidebar_events.rs`). It also holds project home and workspace state in one struct, and the shell module is still large. Project home spans 4 files (about 3.2K LOC), and so does the Inbox (about 6K). Many files are over 500 lines.
- How, one PR each with tests moved: (1) ProjectHomeView, (2) `active: Destination`, holding one Entity per destination; seat selection and roster keys move with it so the sidebar stops taking mirrored props. Use one folder per surface (`inbox/{model,view,detail}.rs`) with production files at 600 lines or fewer. Remove each allow when its function is split. The target shell is 2K LOC or less.
- Depends on: P2-41.

**P2-44 Keyboard handling on GPUI actions and key contexts**, high, rewrite, L
- Merges: APP-10, UX-14, UX-15.
- Evidence: a custom ActionId enum (`keymap.rs:10`, 864 LOC) and one gpui action, against 41 `on_key_down` handlers and about 60-94 raw key comparisons. There are 3 `key_context` uses. `key_handling.rs` is 815, `keyboard.rs` 427 and `key_dispatch.rs` 164. Key-up swallowing hacks sit at `shell.rs:73-75`. `main.rs:51,165-172` already proves the target pattern. The shortcut recorder includes conflict and reset state.
- How: `actions!` per area with `KeyBinding::new(.., Some(context))` defaults, a `.key_context()` on each view root and `.on_action`. User overrides load through `cx.bind_keys`, with a one-time migration of the saved format. Start with the Inbox. Settings > Shortcuts becomes a read-only grouped list with "Open keymap file". About -1.6K LOC.
- Depends on: P2-43 for the shell parts.

**P2-45 Delete generation and epoch counters next to owned tasks**, high, delete, M
- Merges: APP-11.
- Evidence: 43 `*_generation` or `*_epoch` u64 fields next to 33 `Option<Task>`. For example `transcript.rs:532-533` bumps the counter and then drops the task. There are 45 `.detach()` calls.
- How: where a spawn is stored, delete the counter. Where it is detached, store it and then delete the counter. Keep at most 5 for channel results, each with a one-line reason. About -500 LOC.
- Depends on: P2-14 (AbortOnDrop).
- Also: delete generation and epoch counters that only re-check a value the same caller just read. Do not delete `destination_generation` (crates/app/src/shell/project_events.rs mission usage) while it suppresses out-of-order results for a superseded destination: P2-17 cancellation does not replace that check. Remove it only with a concrete current-scope or cancellation replacement that preserves the suppression. Keep authorization, no-replay and refusal checks.
**P2-70 Remove the unknown-outcome and no-replay machinery**, high, delete, M
- Source: the user's decision (24 Nov): the rule "never rerun an interrupted tool call or sent message" is not wanted. Hull is a harness; it does not track whether an action ran.
- Evidence: write-ahead effect ledger (three SQLite transactions per tool call), startup reconciliation, interrupted-result bookkeeping, unknown-outcome states in Inbox answers, sends and Away writes, and the tests that pin them (`restart_mid_tool_appends_interrupted_result_and_never_reruns_tool` and similar). Inventory: `~/.openrig/evidence/hull/OVERBUILT-MASTER-LIST.md` families A2, A4, C5, E1.
- How: a run interrupted by quit or crash simply ends as "Interrupted"; on reopen the chat shows that and the user continues or resends. Nothing resumes automatically, so nothing reruns automatically, and nothing records whether a tool "may have run". Delete the ledger, reconciliation, unknown-outcome states and their tests in the same PRs (P2-39 rule). Provider-refused requests are still not retried.
- Accept: kill the app mid-turn and reopen: the chat shows the turn as interrupted, the message box works, and no tool runs by itself. `grep -ri "unknown.outcome\|reconcil" crates` finds no production code. Net deletion of lines and tests.

**P2-71 Missions, slices and pods: keep, dead simple**, medium, simplify, M
- Source: the user's decision (24 Nov): missions, slices and pods are how seats are organised; they must not be complicated.
- Definitions: a pod is a named group of seats. A mission is a name and a goal. A slice is a named piece of a mission with an owner seat and a done/not-done mark. That is all.
- How: store them in the project's team file (P3-33) and read them from there; delete the extra mission/slice/task state machine, admission/revision/cursor bookkeeping and the mutation-round/snapshot/source-pin machinery around them. The UI shows plain lists (see the FigCraft pages) with add, rename, assign and delete.
- Accept: create a pod, a mission with two slices, assign a seat to a slice, rename and delete each, all from the UI; the team file shows exactly those names and nothing else; deleting the project folder removes them. Fewer tables, no revision or cursor fields on them.
- Depends on: P3-33.

**P2-72 Simplify the code under the kept features: Inbox, Away, Learned, Routines**, high, simplify, L
- Source: the user's decision (24 Nov): Inbox, Away (including "Ask Hull again"), Learned (including the evidence rows and Forget) and Routines all stay; the UI matches FigCraft; the code underneath is simplified wherever it is bigger than the job.
- Evidence: decisions/Inbox about 10.8k lines, routines about 7.7k, Away/briefing about 2.3k, Learned about 1.3k (master list B2-B5), per-occurrence fingerprints, wake-intent retry ledger, signed briefing cursors, revision cursors.
- How: implement P2-09 (one mutable row per decision), P2-11 (one routines table, one scheduler loop) and P2-13 (one event stream); plain paging instead of signed cursors; the Away/briefing simplification of P3-35 belongs here; delete what FigCraft no longer shows. Keep every feature the user listed.
- Accept: each feature still does everything in its FigCraft frames; production lines for these four areas drop by at least a third; no signed cursors, wake-intent ledger or per-occurrence admission remain.

**P2-73 Simplify the code under the kept features: seats, chat, providers, composer, tools**, high, simplify, L
- Source: the user's decision (24 Nov): seats and chat, model per provider with a default, OAuth sign-in (OpenAI and Claude subscriptions; API keys later), skills, MCP, hooks, web search/fetch, voice and file attach all stay.
- Evidence: seat view about 14.6k lines (store, runtime, app), provider routing and auth about 3k, two tool systems side by side (`RuntimeTool` and the `ToolBackend` enum plus a 925-line dispatcher), per-operation admission on 88 call sites, per-tool paging/validation/cancel copies.
- How: follow pi-rust and jcode for auth and tools (P3-27, P3-29, P2-23, P2-24); OAuth sign-in first; delete the plumbing marked C1-C10 in the master list as pages and tools are rebuilt. No new auth tests: one real sign-in per provider by the user is the acceptance.
- Accept: UI unchanged from FigCraft; one tool system; no per-call admission gate; one run lifecycle module; OpenAI and Claude OAuth sign-in works end to end once when the user signs in.

**P2-74 Command palette and editable shortcuts: keep, simplify, draw the palette**, medium, simplify, M
- Source: the user's decision (24 Nov): the command palette and editable shortcuts both stay.
- Evidence: the palette (about 1.6k lines with the keymap) has no FigCraft frame; shortcut recording and conflict handling run on a custom ActionId system with many raw key handlers (P2-44).
- How: FigCraft draws the palette frames first; move to GPUI actions and key contexts (P2-44); keep recording, reset and the conflict message; drop everything else.
- Accept: palette frames exist and the build matches them; a shortcut can be recorded, reset and restored; the custom key-handler count falls to the P2-44 target.

**P2-75 Remove the remaining unrequested pieces**, medium, delete, S-M
- Source: the user's decisions (24 Nov).
- Items: project-lead REVOKED state end to end (state, revoke and restore paths, Project Home "no lead" view, disabled Message-lead and Cmd-N, tests, capture seed); the onboarding walkthrough card; the review-link confirmation flows in Inbox; the per-project appearance submenu in the project switcher (light/dark/system is chosen once, in Settings).
- How: delete code, tests and fixtures together, one small PR per item.
- Accept: none of those controls or states exists; the matching tests are gone; main stays green.

### Phase 3: the UX core loop

**Design source for P3-17, P3-18 and P3-20 to P3-24.** One file: `/Users/light/Documents/Hull-design/hull-composer-v2.figcraft` (title "Hull · Product design"), pages `00 · Design system`, `01 · App shell & chat`, `02 · Models & skills`, `03 · Settings`, `04 · References`, `05 · Onboarding`. Open it read-only in FigCraft (`~/.local/bin/figcraft-cli`, or the FigCraft app) and look nodes up by ID; a node is a design, never proof that code matches it. Tags: **approved** (owner wording in the named thread), **proposed** (requested or drafted, no explicit approval found), **obsolete** (do not build). Resolved against the live file on 2026-11-15.
- P3-17 proposed, page 01: Sidebar parts and states 34359738369 (Rail buttons 34359738447, focus 34359738454); Shell collapsed rail light 30064772799, dark 34359738487; Narrow 760 rail 30064772867, dark 34359738555; overlay 30064772933, dark 34359738621.
- P3-18 proposed, page 01: Shell expanded light 30064772623, dark 30064772711, plus the P3-17 frames; Project switcher states 34359738745; Dropdown / Project examples 64424512447. Page 00: App shell / Titlebar 64424516218; generic Rail / Seat 64424526011 and Sidebar / Seat 64424526022 (proposed, thread 55834574921; thread 55834574922 is Send/Stop icon-link feedback, not seat approval). Seat icon catalog 60129542206 is approved (thread 55834574909). The overlay shadow numbers are not approved.
- P3-20 approved (thread 55834574894), page 03: Providers 64424512529, connected 64424513912; Learned sample 64424512742, empty 64424513795, Reset confirmation 64424514016; Shortcuts 64424512955, interactions 64424512086; Voice 64424513168 (approved for the existing dictation controls only; the install card inside it is a later proposal); page 00 Settings / Sidebar 64424517601. Voice install (thread 55834574918; implemented in #3543): page 00 Settings / Voice model 64424520814 (Not installed 64424520798, Downloading 64424520815, Verifying 64424520831, Failed 64424520847, Installed 64424520863); page 03 light cards 64424520903, 64424520938, 64424520973, 64424521008, 64424521043 and dark card frames 64424520919, 64424520954, 64424520989, 64424521024, 64424521059 (cards only, not full dark Settings).
- P3-21 approved (thread 55834574901), page 01: Hull chat light rest 64424514072, focused 64424514099; dark rest 64424514126, focused 64424514153; seat and lead keyboard focus 24 (composer 27) and 249 (composer 252). Other composer states, parity unknown: Empty 2, Provider not connected 46 (superseded by first-run recovery), Running (Stop) 72, Failed send 103, Schedule 128, Model changed 150, Dark Empty 227.
- P3-22: welcome Shell expanded 30064772623 and 30064772711 is adopted in this audit.
- P3-23 proposed, page 02: Rebuilt 4294967406; Picker loaded 30064771989, dark 30064771922, empty search 30064771863, keyboard focus 30064771803, selected and pending 30064771740, discovery failed 30064771665, not connected 30064771606, loading 30064771239, long list 30064772086; /skill list 30064772278, filtered 30064772359, no match 30064772437, inserted 30064772512, dark 30064772541; page 00 Dropdown 64424519432, Dropdown / Option 64424515401.
- P3-24 approved (thread 55834574917), page 01: Transcript views 60129542594; page 00 Transcript / Tool activity 64424511008 (Running 64424510987, Collapsed 64424510994, Expanded 64424511001). Proposed generic fallback: Working 64424518431, Progress / Hull spinner 64424518416, page 01 working between actions 64424518445. Obsolete, never build: the hidden compaction summary 60129542613 and its toggle 60129542959 (owner direction 55834574860); the Compaction divider 60129542612 stays.

**P3-03 Answer questions in the thread that asked them**, blocker, rewrite, M
- Merges: UX-04.
- Evidence: Hull and project-seat transcripts render the shared inline `DecisionsView` for questions (`transcript/questions.rs`). Mounted scripted journeys in `seat_view/tests/live_questions.rs` answer in each chat and observe automatic continuation. The Inbox remains the aggregate view.
- Boundary: native clean-install answering and continuation with a real model remain unverified in both chats.
- How: verify the existing inline answer and continuation path on a clean install with a real model. Preserve the shared decision command and Inbox aggregate.
- Depends on: P2-09.

**P3-13 Recapture README screenshots from the pinned build**, medium, fix, S
- Merges: UX-22.
- Evidence: screenshots show a sidebar "Needs you" list that no code renders and grey dots on idle seats (the code draws Running only). There is no Hull chat shot. They were last changed at `41630279a`.
- How: recapture with `scripts/ui-capture/dev.sh` in the order Hull chat with delegation, seat with tool rows, Inbox, palette. Put the build SHA in the caption.
- Depends on: P3-01 to P3-03 and P3-05.

**P3-18 Shell polish pass: rail top inset, seat icons, chat column, one composer status**, medium, fix, S-M
- Evidence: from the first user trial of main 1185ea7a (designer native review of the trial bundle, light). (a) Rail: the first item (Hull chat) sits 2-6px under the title-row hairline, so the rail looks jammed against the top; #3166 changed shape and size, not the top inset. (b) Expanded sidebar: seat rows are plain text indented about 56px with no icon while the collapsed rail shows letter avatars and the project row has a folder icon; the Hull/Inbox, projects and seats groups have no gap between them. (c) Chat: the page title is left-aligned at the pane edge while messages, composer and notices share a centred column (max 720px in code), and the composer pill can stack up to three status lines (notice, chip row, error or Next). (d) Model picker: the popup is sound after #3134; the rough part is its placement and the stacked notices. Seat symbols: the owner adopted the 64-symbol catalog (FigCraft 60129542206, thread 55834574909) and #3278 derives symbol and hue from the seat id, so collisions are possible; reconcile the assignment rule, collision handling and agent-managed identity before claiming parity (no manual team control beyond a seat's model). The 760px overlay shadow is requested but not built, and its numbers in FigCraft are not owner-approved.
- Boundary (rechecked on main 3dfdd9ddf with signed offscreen stills of a seat chat, light and dark, 1280 and 760): the rail's first icon sits one gap below the title row, expanded seat rows carry their avatar, the groups have gaps, and one prioritized status line shows inside the composer, above the editor. The seat header's left and right edges equal the message column at 1280 (title and message text share one left edge; chips and copy icons share the work plan's right edge). The Hull chat has no header since #3559. At 760 the turn navigator's 52px gutter indents the message text relative to the header, work plan and composer; no approved frame shows that narrow layout, so the gutter is kept as a practical accepted tradeoff (indenting the whole column would cost usable width and hiding the rail would remove the navigator; not an owner-approval gate). Not observed: native light and dark, a running-seat dot fixture, picker placement beyond #3589.
- How (remaining work only): shipped and no longer listed: the rail top inset, expanded seat rows with the rail avatar, group gaps, headers aligned to the message column, one prioritized composer status line (above the editor since #3578, with the NoRoute reason and Connect kept separate), and the picker size and no-match state (#3588, #3589). Still to do: reconcile the seat symbol assignment, collision handling and agent-managed identity before claiming catalog parity (#3278 derives symbol and hue from the seat id; no manual team control beyond a seat's model); a running-seat dot fixture; the 760 overlay shadow is requested but not built and its FigCraft numbers are not owner-approved.
- Accept: proportionate independent evidence for what still changes (tests or stills for the symbol rule and the running dot), with unobserved states disclosed rather than gated: native light and dark, and the project switcher and project actions menus natively against FigCraft. No regression of the P3-15, P3-17 and sidebar-collapse acceptance. The narrow navigator gutter stays as accepted above.
- Depends on: sidebar collapse (#3178).

**P3-19 Remove Auto model selection**, high, fix, M
- Evidence: creation paths pin a configured route, existing unselected seats pin when a route becomes available, and the production picker offers explicit routes rather than Auto. `SeatModelTarget::HostDefault` remains as persisted compatibility for seats without an available route. `model_restart` covers a new seat and an existing unselected seat across a later default change.
- How: pin an explicit route for each seat, including agent-created seats, without resetting existing data. Resolve old unselected or HostDefault values once when a route becomes available. Keep missing-provider recovery, model discovery and next-turn pending behavior. Remove the Auto picker option and label; show the selected provider and model.
- Accept: first run with and without a provider, agent-created seats, persisted selections and later default changes, picker interaction, routines, Away and CLI all use the intended explicit route across restart. Review the updated picker against the approved design using observed behavior and captures; disclose unobserved native states. Retire the compatibility variant at the next independently required schema bump.

**P3-20 Settings redesign from the approved FigCraft Settings page**, medium, restructure, L
- Evidence: shipped. #3433 (merged 5c3ef9c0b; supersedes #3288) delivered Settings one page at a time with Providers, Shortcuts and Learned redesigned; #3543 (merged 67c1a5ed0) delivered the in-app Voice model install (Download, progress, Cancel, Failed with Try again, Download again for an incomplete model, Installed), the composer microphone opening Settings > Voice without a model, and the ownership-safe replace-after-verify installer (#3522: only a folder carrying Hull's own NOTICE.txt, or an empty one, is replaced; any other folder is left untouched and shown that way from first render). Observed: signed offscreen stills of Providers, Learned empty and Shortcuts at #3433 heads (its Voice stills show Hold to talk only), and of the Voice Not installed card at the pre-merge #3543 head 1a266c03f (not the merged f363b9aa4: later commits changed the Incomplete and Blocked states, their copy and the installer's model-state check, so those states have no capture; the Not installed card itself was not changed), light and dark, wide and 760, hosted on those PRs; mounted tests for the Voice states and the keyboard path to the microphone; independent source, copy and capture reviews on both PRs. Spec rows: `settings-shortcuts.md`, `learned.md`.
- Still open, not demonstrated: Providers connected, partial and failure rows (need credentials); Learned with evidence, Forget, Reset and paused; Shortcuts recording and conflict natively; Voice Installing, Cancel, Failed, Incomplete, Blocked and Installed on screen and a real download (the offscreen scenarios cannot drive them); hover, pressed and focus captures; native keyboard and VoiceOver on Settings and Voice. Dark Settings frames and the dark recording and conflict states are not illustrated in FigCraft. Reopening Settings keeps the page for the view lifetime only; persistence across restart is unproven and no GOAL requirement for it was found. File access has no approved design.
- Recorded deviations, kept until the owner decides otherwise: text provider names and no logo tiles (no verified redistribution permission for the marks: the OpenAI brand page asks for permission via partnercomms@openai.com; the Anthropic Trademark Guidelines allow marks only as approved beforehand); the Providers and Learned column is centred (card x414 at 1280) while the frame anchors it at x400; Shortcuts rows reserve a recording hint line so recording does not move the rows below (first-to-second chip pitch 56px against the frame's 45px); Reset follows its content rather than the frame's fixed gap; confirmation buttons keep default styling (the frame shows a red Confirm). The states above are disclosed, not gates: close P3-20 once no genuine product or design work remains, with proportionate independent evidence for what changed and the unobserved states stated.

**P3-21 Composer focus and glow states as approved**, medium, fix, S
- Evidence: owner approved the states in FigCraft thread 55834574901 (Hull rest and focus 64424514072, 64424514099, 64424514126, 64424514153; seat and lead keyboard focus 24/27 and 249/252). On main the states are in code: seat and lead composers draw the ring only on keyboard focus (`composer_pill/outline.rs` `keyboard_ring_visible`), the Hull chat has no ring and its glow strengthens on focus (`GlowLevel`), and `composer_focus_ring` is gone. Native verification of each composer state is still open. The glow itself matches the design within about 2 of 765 (light and dark, offscreen; native light checked); upper-edge, below-card and GPU cost stay open in #3284.
- How: seat and lead composers get a 1px accent outline inside the 12px card only on keyboard focus; the Hull chat gets no ring and a stronger glow (design 100px at 30%, rest 40px at 12%) on focus or click. Delete `composer_focus_ring` and its gap layer.
- Accept: native light and dark, keyboard versus pointer focus for each composer kind; focus contrast of at least 3:1 from tokens; no ring on the Hull chat. Check each composer state in the frames natively, parity UNKNOWN until then: empty, provider disconnected, running with Stop, failed send with Edit and resend, Schedule, model changed and saved, Hull rest and focus, seat and lead keyboard focus (light and dark).


**P3-23 Composer menus: model picker and / skill list**, medium, fix, M
- Evidence: the picker has a searchable model list and catalog, discovery, loading, timeout and not-connected states (`model_picker`, `composer_pill/model_menu.rs`); the / list (`seat_view/command_suggestions.rs`) groups results by actual source with descriptions. Mounted tests cover filtering, keyboard selection and draft-only insertion. Native visual parity with the frames (picker 30064771989 and siblings, skills 30064772278 and siblings) remains unknown.
- How: verify picker and skill list against the frames with every state taken from real data. "Manage skills" and tokenized insertion are built only if GOAL or the owner confirm them as capabilities; no machinery added only to match a visual.
- Status rule: the picker keyboard legend (arrows move, Return select, Esc close, Left search) is transient picker guidance, not a composer status line. It shows only while the picker is open and keyboard-focused, sits under the chip in flow, is removed on close, and never replaces or hides a notice. The single composer status line rule (notice, error or Next) is unchanged.
- Accept: native light and dark with keyboard; selecting a skill never sends; tags never invent state.
- Discovery accept (live-success, failure/timeout, configured seat model, empty): when live listing succeeds, the picker lists the models each route returned. Discovery has one overall 30-second deadline across all routes, and each wait gets the remaining duration, not a fresh budget per route. A route that fails keeps the other routes' models and the status reports failure. When the deadline ends the listing, models from routes that already finished are kept and the status says discovery is incomplete; routes skipped after that timeout are not listed and are not claimed. The fallback labelling the user asked for is retained: configured and seat-used route models always appear with their real state, an empty listing shows only configured routes, and no availability is invented. Coverage today: the per-route aggregation is tested deterministically (all routes finish; a timeout keeps finished routes; a cancelled listing starts no route). Not covered: a real provider over the network, the 30s deadline itself, and full live discovery, which need a local mock provider or a runtime test seam.
- Speed and layout (user report, 2026-11-22): the picker is slow to open, shows no models until discovery finishes, and does not appear to reuse models it already listed; it also looks messier than the FigCraft picker. Show the last known models for each route immediately from a cache and refresh them in the background, so opening the picker is instant and a slow or failing route never blocks the others. The refreshed list replaces the cached one when it arrives, with the loading and failure states from the frames. Match the picker frames (30064771989 and siblings) for layout, spacing, rows, icons and copy, built from a live-frame values sheet with a picture-level overlay. Accept: with a warm cache the picker lists models with no visible wait; a cold open shows the loading state, then the list; a failed route keeps its cached models and reports the failure; the picture matches the frame in light and dark.

**P3-24 Transcript activity line and approved states**, medium, fix, S-M
- Evidence: owner approved the transcript activity visual (FigCraft thread 55834574917, frame 60129542594; Working line frames 64424518445, 64424518431, 64424518416). Code on main: tool activity is observed per run (`transcript/activity.rs`; `ToolActivitySnapshot` carries the run, attempt, sequence, `active_call_count`, phase and an optional fixed allowlisted description), finished calls show as summary rows (`transcript/presentation/tool_calls.rs`; for example 'Message to {recipient}' with a Sent or Queued preview, and counted lines for list calls; the FigCraft sample text 'Messaged Hull lead' is illustrative), the Hull spinner exists with a static reduced-motion phase (`hull_spinner.rs`), and an empty transcript shows a centred 'Working…' or 'Using a tool…' status with `Role::Status`. #3368 adds the inline status under messages and #3378 adds fixed descriptions for recognized tools; unknown or overlapping calls use the generic status, with no arguments, paths, results or errors in descriptions. Mounted activity tests cover placement, status role and terminal disappearance; Runtime tests cover fixed descriptions, overlap and terminal clearing. Native parity remains unverified, and tool details may still expose credentials. Compaction shows only the divider (#3277) and the runtime still compacts; the 'Summary of prior work' text in 60129542594 is superseded by owner direction 55834574860.
- How: one inline status line with the Hull spinner under the last message while a run is active: the running tool's description when the runtime reports one, 'Working' between tools, gone on every terminal state; calls expand to sanitized details. `tool_result_details_text` removes control and bidi characters, redacts URLs and bounds expanded output; `clean_tool_text` applies the same protections to selected summary arguments. Preserve those protections and apply the best-effort credential handling below without claiming complete detection. Preserve the fixed descriptions and generic fallback for unknown or overlapping tools. No hidden reasoning, thought summaries, new event stream or visible compaction summary.
- Accept: native streaming, between tools, tool running, finished and sanitized detail states in light and dark; the line disappears on finish, failure and stop; the spinner is static under reduced motion and VoiceOver reads a status such as 'Hull is working'; no compaction summary anywhere in the UI; tests for terminal disappearance and the status role.
- Credential exposure follow-up: preserve useful tool output while applying proportionate best-effort redaction to recognized credentials in detail, standalone display and copy paths. Trace persistence/provider-history semantics separately before changing canonical tool results; do not claim complete detection. The heuristic does not reliably detect credentials in unstructured prose, encoded or obfuscated values, or provider-specific forms without a recognized name or prefix. Ambiguous plain-text assignments may suppress the rest of their line rather than risk exposing value fragments. Accept: tests cover recognized credential patterns across success, error and denied outputs and copy, preserve benign text, and document remaining unsupported patterns without silently hiding all output.

**P3-25 Shared skill install tool, default off**, medium, build, M
- Evidence: The Discover design (FigCraft 75043) is a proposed flow: live GitHub discovery is not wired on main, and the current `skill` tool only lists and loads installed skills from Project, User and BuiltIn scopes; the user copies a skill into a folder by hand. No install tool exists on main: `skill` (dispatched from `runtime/src/tools/host.rs` to `runtime/src/skill_tool.rs`) only lists and loads installed skills, and GOAL item 15 covers loading, not installing. A skill-install capability therefore needs a GOAL update before it is built.
- How: one shared agent tool, off by default behind a user toggle in Settings > Skills, used by Hull chat and teammates alike. It installs only a candidate from a repository the user has added and trusts, pinned to the resolved full immutable commit ID (not a branch, tag or ref) and bound to the candidate and destination the user saw before any write. Results are visible in the transcript and on the Skills page. It never overwrites an existing folder, never executes skill content, and never retries an unknown outcome automatically; the user chooses any retry.
- Accept: with the toggle off the tool is absent from every agent's tool set. With it on, the test oracles are: an existing target returns Conflict and stays byte-for-byte unchanged; installation never executes SKILL.md or other downloaded content, because the tool has no execution capability; an uncertain outcome causes no automatic retry or replay, and any user-chosen retry is a separate invocation. "Approved" means the UI-selected source identified by scope and source ID plus the exact candidate provenance (resolved full commit ID and skill path). The Discover preview is informational unless a Runtime-issued token binds the displayed path. Absent such a token, state the binding as source ID and scope; the displayed preview path (source snapshot path plus the final slash component of candidate skill_path) is not a write authorization. The Discover UI does not complete this item. Link the GOAL update when it lands.
- Depends on: Discover wired to live GitHub results; a GOAL item for the install capability; Runtime and App agreement on the tool surface.

**P3-26 Seat chat breadcrumb and work-plan bar replace the old header**, medium, build, M
- Evidence: requested by Tayo (FigCraft frame 64424527503, anchored 64424528388; thread 75529). Current main shows the seat header as the task title, falling back to the seat name whenever the title is unavailable (no current task, or a lookup error), with the available role, model and usage metadata (`seat_view/presentation.rs` `render_header`), and the plan as a collapsible "Work plan" toggle with refresh and a 300px scroll (`seat_todo_view.rs`). The code has no breadcrumb, so the requested replacement is not built. P3-18 covers header alignment only and does not cover this replacement.
- How: replace the old seat header with the approved breadcrumb and work-plan bar from the frame, using the existing plan data (`load_seat_todo_plan`) and no new plan state. Keep the model and usage visible where the frame shows them; do not add a second header.
- Accept: the seat chat shows the approved breadcrumb and bar in light and dark at 1280 and 760, matching the exact frame states, with the plan loaded from the saved plan and no duplicate header. The design is not yet exported to this item; the frame state list must be confirmed before build.
- Breadcrumb data: the middle segment is the seat's project-local pod. Resolve `SeatView.pod` (`core/src/seat_view.rs`) against `ProjectRoster.pods` (`PodRecord { id, name }`, `core/src/project.rs`) and show its name. Omit the segment and its separator when the seat has no pod, the ID is unresolved, or the roster lookup fails; never show a placeholder.
- Work-plan button: tooltip and accessible name "Show work plan" when closed and "Hide work plan" when open.
- Depends on: FigCraft export of the approved frame states; App agreement on the seat header lane.

**P4-03 Pre-release real-model smoke and the footprint check**, medium, fix, S
- Merges: none (release gate from the TC-09 revision and the keep list).
- Evidence: `smoke.sh` covers skills, commands, hooks, web, MCP and ask_user using API-key routes in a scratch store. The fixture verifies failed exits and answer results; the real-model run remains. `examples/footprint.rs` measures about 267 KiB per seat.
- Boundary: no real-model release smoke has been independently run. DECISIONS permits clearly labelled ad-hoc non-notarized prereleases without Developer ID; this does not establish clean-install core-loop acceptance.
- How: both run as manual pre-release steps in the checklist, or from release.yml on the integrate runner. Fail if per-seat RSS regresses more than 20% against `architecture.md`.
- Depends on: a configured real provider and a scratch data directory; Developer ID is not a prerequisite for the user-authorized ad-hoc prerelease.

---

**P3-27 Provider sign-in: simplify OAuth, learning from pi-rust and jcode**, high, simplify, M
- Evidence: `openai_siwc.rs` 795 lines vs pi-rust `openai_codex.rs` 317. How: learn the provider auth shape from pi-rust's openai_codex/openai_chatgpt and jcode, reuse the existing Codex login where it works, ChatGPT/Codex then Anthropic; API-key providers follow the same simple path (secondary). Accept: fresh isolated sign-in works on one simple path, and the diff removes more code.

**P3-28 Providers screen lists every model from Codex, Claude and any OpenAI-compatible provider**, medium, fix, S
- Evidence: the Providers screen shows only subscription rows, and OpenAI-compatible APIs such as OpenRouter are not listed. How: one registry path for every OpenAI-compatible provider, as pi-rust does (`registry.rs`); OpenRouter is one instance of it. Accept: every model from Codex (OpenAI), Claude (Anthropic) and each configured OpenAI-compatible provider, including OpenRouter, appears.

**P3-29 Base agent tools and tool/MCP/code-mode calls, learned from pi-rust and jcode**, medium, simplify, M
- How: learn tool exposure (callable, codemode, deferred) and the default tool set from pi-rust (`tool_model.rs`, `registry.rs`, `tools/`) and jcode; add or simplify Hull's base tools and codemode for tools and MCPs. Keep Hull authorization and no-replay; refusal-bound MCP paths stay untouched and are noted, not removed. Accept: base tools and codemode match the learned shape, and the diff removes more code.

**P3-30 Shared interaction animation from one timing set**, medium, build, M
- How: use the spring presets in `docs/design/animation.md`: smooth for large surfaces, snappy for small interactive changes, bouncy sparingly, and the interactive spring for direct manipulation. Shared components own the timing; no per-screen magic numbers. Reduced motion gets a short fade or an immediate change. Accept: intentional animations are owned by shared components and use these tokens; where immediate feedback is better, a change without animation is allowed. Reduced motion is respected.

**P3-31 File/upload entry in the composer**, medium, build, M
- Evidence: Tayo approved the shared capability in FigCraft thread 55834575536 (refs 64424529685, 64424560558, 64424560601 and 64424560534). The Hull and seat screen specs currently keep attachment controls hidden pending Runtime support; current end-to-end support is not established here. Runtime confirms P2-53's completed-work artifact reader and App consumer are separate work, not this composer caller; they do not establish composer upload support.
- How: implement a real file/upload entry in the composer. There is one shared composer component (`composer_pill`); the main Hull chat and the seat chats use it with a slight styling variant, so this is one change, not two. Show a choice menu only when multiple choices are available; invoke the sole available choice directly. Coordinate App and Runtime around the existing implementation owner row `qitem-20261121043850-050bd0ac05b7f815`, then update its scope to match this approval before implementation proceeds. Do not infer file types or persistence guarantees from the approval.
- Accept: the composer, in the Hull chat and in a seat chat, exposes the working entry, each available choice can be selected, a single choice does not show a menu, and the selected file reaches the intended send path. Compare the interaction with the approved frames and report unobserved states; do not claim native parity without observation. Implementation and tests state their supported file behavior and provider limits without silent truncation or dead controls.
- Owner: `dev-app@hull`. Next: coordinate with Runtime and reconcile the existing owner row's narrower text-file scope with the approved shared capability; date 2026-11-21.

**P3-32 Message sender labels name the real sender in every seat chat**, medium, fix, S
- Evidence: reported by Tayo from the running Test Hull Project 1 app and seen in the accessibility tree of the live window. A seat's own replies are labelled "Assistant". In a teammate seat the first message can read as from "You" although the project lead or the main Hull chat sent it. Incoming seat messages read "Message from Lead (a teammate on this project)" even when the sender is another seat such as Social Strategy & Insights or Content & Editorial. The main Hull chat is called "the Hull lead" in message text. In the Lead seat, a message the Lead sent through Send Message comes back into its own transcript as from "Lead", and the same completion text appears twice.
- Boundary: only project leads are leads. The main Hull chat is "Hull". This item does not change who can message whom.
- How: label every message by its actual sender. The user is "You"; a seat's own replies use that seat's name, never "Assistant"; a message from another seat uses that seat's name; a message from the main chat uses "Hull". The delivery wrapper text uses the real sender name and no "lead" unless the sender is a project lead. A seat never receives its own Send Message output as a teammate message, and a message appears once.
- Accept: in a project with a Lead and two other seats, open each seat chat and the Lead chat: the first message, every follow-up and every reply carry the true sender name; no "Assistant" label, no "Lead" label on a non-lead seat, no "Hull lead" wording, no self-delivery, no duplicate. Compare layout with the FigCraft transcript frames.
- Depends on: none.

**P3-33 Team definitions live in the project folder, not only in SQLite**, medium, build, M
- Evidence: reported by Tayo. The Store tables list (§2) keeps `projects`, `pods`, `seats` and `missions` only in SQLite, so opening a folder or repo that was worked in before restores nothing from the folder itself, and the definitions can't be read, edited or committed. OpenRig keeps these as files in the project and reloads them on open.
- How: keep it basic. Write the definitions of the project, its missions, pods and seats (names, roles, model choice, pod membership, mission goals) as one small plain-text file in the project folder (for example `.hull/team.toml`), written when the user changes them. When a folder is opened, read that file and create what is missing in the app; the file wins for definitions. SQLite keeps only runtime state (runs, messages, todo, last active). A missing or invalid file never blocks opening: show the path and the reason and continue with defaults. No migration framework, no sync daemon, no merge logic.
- Accept: create a project with a lead, two seats, a pod and a mission; the file appears in the folder with those definitions and no runtime state; delete the app's data folder, reopen the same folder, and the same project, pod, seats and mission are back; editing a seat name in the file shows after reopen; a broken file shows its path and error and the app still opens.
- Depends on: none. The seat and mission DTOs already exist in hull-core.

**P3-34 Make project results and evidence understandable**, high, simplify, M
- Evidence: Tayo reports that result screens are confusing (FigCraft thread 81604423873). Project Home shows page counts and ordinal evidence references; the evidence viewer exposes byte ranges and UTF-8 boundaries. Generated evidence is serialized Message JSON but the viewer shows its raw bytes as text. Separate evidence items lack useful human labels.
- How: follow the live FigCraft result journey. Show readable result and evidence content with meaningful labels and a simple continuation, not transport details. Keep every artifact discoverable, with a plain safe action for unavailable or unsupported content. Remove duplicate App page-shape checks only after public Runtime contract tests guarantee the same properties; retain current-item and stale-request binding.
- Accept: a completed result with multiple distinct artifacts can be opened, identified, read and continued without exposing JSON, byte offsets or cursors as user-facing machinery; unavailable and non-text evidence have an honest safe path. Tests cover bounded continuation, authorization, revision binding, project and symlink confinement, proof verification and stale responses. Accepting work remains explicit; reading never reruns work.

**P3-35 Simplify Away and return briefing machinery**, high, simplify, M
- Evidence: Tayo requested an end-to-end cleanup of result, Away and Briefing complexity in FigCraft thread 81604423873. Away answer and continuation and return briefing work are in progress; assess the current paths and live journey rather than adding parallel state or deleting functionality.
- How: trace user tasks and current App, Runtime and Store paths; remove evidenced duplicate state, validation and transport-facing UI where a simpler existing seam preserves behavior. Follow the live FigCraft briefing. Add pagination only if the trace establishes a required bounded-read contract under GOAL 20. Keep authorization, data integrity, actual decision and basis, continuation and no-replay protections.
- Accept: Away answers continue each source once and the return briefing shows decisions and their basis across restart; the visible journey is understandable and matches the live design. Tests cover required bounds, failures and stale data without replaying delivered actions; identify the removed machinery and any retained safeguard.
- Update (24 Nov): folded into P2-72 (the user keeps Away and the briefing; the code under them is simplified there).

**P3-36 App-wide polish through a few shared systems**, high, simplify, M-L
- Source: the user's review of the live app (25 Nov). The examples below are only examples of a class: layout shifts when something expands, states that match no FigCraft frame, system-prompt text in chat, scrolls and jumps that snap instead of animating (Follow latest, the outline jump), and any other place where behaviour is jumpy, one-off or inconsistent.
- How, in order: (1) the product owner does ONE sweep of the whole app against the live FigCraft design and writes a single list of every such case, grouped by the shared mechanism that fixes it (expand/collapse row, scroll and jump helper, one timing set P3-30, spacing and type tokens, hidden system entries); (2) App builds each shared mechanism once and migrates every screen onto it, deleting the one-off versions; (3) FigCraft supplies any missing state values; (4) the product owner re-checks the merged build once and sends one list of leftovers.
- Accept: no layout shift on expand/collapse; every scroll/jump/expand uses the shared helper and timing set and stops when the user scrolls; no system-prompt text in any chat; each state matches its FigCraft frame; net lines negative.
- Owner: product owner (sweep and re-check), App (shared systems), FigCraft (values).

## 4. What to keep

**Architecture and runtime**
- The crate dependency direction. Runtime as the single facade.
- `bounded_process.rs`, one spawn path with process-group kill.
- `turn_loop.rs`, compaction as a plain summarize with tool-output pruning, and queued mid-run seat messages (GOAL 5).
- Route fallback on RateLimited, Transient and MaxTokens.
- `tool_schema.rs` as the one schema check.
- The pure `hooks.rs` decision functions. Skills, commands and hooks read standard file formats, with no plugin platform.
- `project_file_read/open.rs` symlink-escape rejection, the `project_apply_patch` parse/write split, ripgrep-crate search, and web_fetch DNS pinning with the local-redirect block.
- `examples/footprint.rs` and the footprint baseline as a number.
- Production code with effectively zero unwrap, and behaviour-sentence test names.

**Store**
- One SQLite file, WAL, `foreign_keys=ON`, an exclusive fs4 coordinator lock with its clear error, and a synchronous Store called through `spawn_blocking`.
- Fresh-schema-only initialisation from one SQL file.
- Enum CHECK constraints, the transcripts `(run_id, seq)` shape, the partial-unique-index idea, and the projects, pods, missions and slices tables.
- Durable todos with one active item, the mutex-hold warning, and typed StoreError with `is_kind`.

**Providers, MCP, core, voice**
- The object-safe Provider trait with its cancellation contract, the SSE decoder, retry-after and rate-limit parsing, bounded body reads, and integer pricing stamped with the catalog revision.
- The cross-process OAuth refresh lock, SIWC JWKS validation, Hull-owned Keychain, and redacted Debug output.
- rmcp with `reinit_on_expired_session=false`, catalog-revision guards, and shared MCP sessions (GOAL 13).
- `opaque_id!` UUIDv7 ids, Scope parse-don't-validate, every DomainEvent having a producer, and core with no IO.
- Local Parakeet transcription with SHA-pinned archives, and cpal plus ringbuf capture.
- The jiff bundled tz and the DST rules in DECISIONS.

**App and UX**
- Major surfaces already as Entities. gpui-component Input, Button, PopupMenu, Tooltip and Kbd. `components/markdown.rs` on TextView.
- `format.rs`, `list_nav`, `list_state`, `theme.rs` tokens with increase-contrast, the token ratchet, and the editable keymap feature.
- tokio confined to one runtime thread bridged into GPUI. `panic_log.rs`.
- Offscreen capture as an opt-in feature, `scripts/ui-capture/dev.sh`, and the `capture_seed` example.
- Honest unknown states ("Cost unknown", "at least $X", skeletons). Status dot only when running. Inbox J/K, number keys, Enter and Esc. Stop replacing Send. Drafts surviving restart. Copy on turns and code.
- The context ring with cache hit rate, the 720px chat column, the compaction divider, one autonomy switch and no approval gates, the plain-wording and no-em-dash rules, independent visual and behavior review, and the Cmd-K palette with no-match guidance. Chat-completions can report total prompt tokens while the ring is omitted: transient usage retains normalized input and optional cache fields, not the reported total, and the ring requires both cache-read and cache-write counts. Do not infer an omitted cache field as zero.
- Inbox link safety: URL confirmation, `safe_reference_text`, sanitised references.

**Tests and tooling**
- fmt and strict Clippy on PRs, SHA-pinned actions, the pinned toolchain, and `[lints] workspace = true`.
- Real-binary CLI tests, crash and restart child-process tests, the store single-instance test, the real MCP stdio fixture, and `smoke.sh`.

**Docs**
- The GOAL capability list and alpha bar. The AGENTS product principles (`:9-11`, `:72`, `:81-83`) and Rust rules (`:86-89`, once enforced). The DECISIONS entry format and its core calls.
- Screen specs as one-page targets, `patterns.md`, the ia.md job-to-reference mapping, the Mobbin references, and the README structure.
- The slice 14 direction (delete bias, line budgets).

---

## 5. Alpha release checklist

**Build and distribution**
- [x] Verify the exact downloadable artifact, source SHA and applicable CI; clearly label ad-hoc signing, lack of notarization and platform requirements. (QA verified checksum and signature of dev-000315 against its source SHA and CI; ad-hoc signed, not notarized, macOS 26+, Apple Silicon.)
- [x] Release binary loads no dotenv or `CARGO_MANIFEST_DIR` paths.

**Install and first run**
- [x] A downloaded zip installs and opens using the documented ad-hoc macOS steps; report any Gatekeeper interaction honestly. (Gatekeeper blocks the first open; the dialog's default button is Move to Bin, so the steps say: choose Done, then Privacy & Security -> Open Anyway. Done by the owner and by QA.)
- [x] First run reaches Hull chat, connects a provider, sends and continues without requiring a project; Open folder remains available (P3-01, P3-02). (QA: signed main `12b72e96b`, fresh setup with real provider auth: GPT-6 Luna answered twice in Hull chat with no project; Open folder visible. A real-data copy also opened to Hull chat and continued. Evidence: `/Users/light/.openrig/evidence/hull/p4-03-current-main-20261125`.)
- [x] The README quick start works for someone outside the team. (QA followed it from a scratch clone, fixed the path in #3817; provider sign-in is the owner's one-time step.)

**Data safety and restart**
- [x] Killing the app mid-tool and relaunching marks the run interrupted. The next provider request is well-formed, and the tool is not re-run.
- [x] Secret-pattern grep: the operator reports zero hits in the real Hull data directory, including SQLite/WAL, artifacts and panic log; #3796 found none in a fresh no-provider scratch CLI status run. This is a pattern-limited scan, not proof against unknown credential formats; network headers and provider errors were not independently inspected.

**Crash and error handling**
- [x] `panic_log.rs` writes a bounded, redacted panic file. No `unwrap` or `expect` in production code (lint deny, P0-13).
- [x] No unlogged `let _ =` on fallible calls. Provider errors show the provider's own scrubbed message.
- [ ] One plain message for runtime start failure, with expandable details. No internal vocabulary in user copy (P3-10).

**Performance budgets** (targets in architecture.md, measured by the footprint example and a 50k-event store test)
- [x] Cold launch to first usable frame: five scratch launches of `e2e3b042` had a tracing-span median of 882.671ms, all under 2s; Welcome was observed without resizing. No startup stall was observed in this batch; the earlier intermittent stall's cause remains unknown.
- [x] Per-seat RSS is no worse than the baseline of about 267 KiB per added seat plus 20%: `5139f930` measured 64.0 KiB at 5 and 56.4 KiB at 20 seats against a 320.4 KiB limit.
- [x] Idle CPU is near zero: five-sample medians at 1, 5 and 20 seats were 0.397%, 0.394% and 0.396% on `5139f930`.
- [x] No 250ms polling (P2-13). The sidebar refresh retry loop is gone (#3834); a source grep on main 00607c0 leaves only voice timing and a test timeout. (dev-cleanup, QA)
- [x] At 50k events: the first transcript page and chat history page load in under 20 ms (measured 0.3-0.7 ms), and the Away briefing in under 100 ms (measured 65 ms, down from 160 ms). Loading all 50k messages at once (156 ms) is not a user path. No store call holds the mutex over 100 ms in debug. (Measured by dev-store on main 00607c019; targets set by the product owner on 25 Nov.)
- [x] Per-tool-call overhead: a scripted project glob at `b077d47b8` made two Store calls, one to persist the assistant tool-call message and one to persist its result; dispatch and post-tool hooks made zero with no hooks configured. No write-ahead ledger calls. Other tools and configured hooks can make their own Store calls.

**Capabilities (GOAL acceptance)**
- [ ] Hull chat delegates, shows delegation rows and answers questions inline (P3-03).
- [x] Inbox answer routes back. Away mode answers, logs its reasoning and shows the briefing. Signed `69c731416`, real-data copy: Inbox answer Hi reached Hull; Away chose Brief with reasoning and showed it in the return briefing (exit queue row `qitem-20261124033647-f0c71ca352036d88`).
- [x] A routine wakes a dormant seat, and the result lands in the inbox or briefing (P2-11).
- [x] Per-seat and per-mission cost and cache hit rate are visible for the default models.
- [x] `hull -p` pipe mode works headless: 17 focused CLI tests passed on `23bdd6db`, including a local mock provider, piped context and a second turn.
- [ ] Voice dictation works with the `voice` feature on. Missing-model and existing-model-no-network tests passed; actual microphone dictation was not exercised.
- [x] The manual pre-release `smoke.sh --real-model` passed on `12b72e96b` using OpenAI `gpt-6-luna`, low effort, with a signed CLI and scratch data. Evidence: `/Users/light/.openrig/evidence/hull/qitem-20261125085303-f22a7d27dc8a22ec/smoke.log` (P4-03).

**Docs and repo hygiene**
- [x] About 9 maintained docs, link check green, no `missions/` and no ADRs (P0-17 to P0-19).
- [x] README screenshots are recaptured from release source SHA da138e034 (dev-000354), using a seeded offscreen development build, not the downloadable binary (P3-13).
- [x] CI green with PR tests, the ratchet script and the lint denies, and ratchet baselines no worse than at freeze. (Verified by review-code: main Rust CI run 45571739602 green on da138e03, fmt, clippy, ratchet, tests; no baseline counter worse than at the freeze, e.g. store_error_variants 107->70, too_many_lines 466->305.)

---

## 6. Open questions only the owner can decide

| # | Question | Recommendation |
|---|---|---|
| Q7 | Should user-model learning default to on? | On by default, with a visible off switch in Settings. "Use" follows away mode. A model that does nothing by default cannot deliver away mode. |
| Q12 | Hull chat home vs "Hull" naming: keep "Hull chat" as the sidebar label? | Keep "Hull chat" per GOAL, use "Hull" only for the app, and never name a demo project "Hull". |
| Q13 | Delete `docs/adr/` and fold still-true lines into DECISIONS, and remove `project.yaml` if OpenRig no longer needs it? | Delete the ADRs now (they actively defend machinery being removed). Leave `project.yaml` until the rig is confirmed to no longer read it. |
| Q14 | After the alpha tag, carry `user_profile` and `routines` across schema bumps? | Yes, with a plain SQL copy of those two tables (not a migration framework). Everything else may still start fresh. |
| Q15 | Keep the full shortcut recorder or editor for alpha? | No. A read-only list plus "Open keymap file". Rebinding still works through the file. |
| Q16 | Which CLI subcommands stay (`seat send`, `transcript`, `inbox`)? | Keep any subcommand referenced by scripts or the rig. Fold the rest into `hull -p` flags. Decide after the grep in P2-31. |

## 7. Gate and restriction inventory

The owner requested this inventory, including justified and uncertain restrictions. It is not a release gate. Entries describe observed behavior at the cited revision, not proof that a restriction is effective on every path. Keep required safety invariants when removing an unsupported restriction.

### Store and decision paths

Reviewed at `76a0f4d87`; paths below are under `crates/store/src` unless stated otherwise.

- **Uncertain:** `decision.rs:106-115` permits only User to read Host decisions, introduced in `ad117540f` (#3261). The current Runtime Away tool supplies User on this path, so an effective agent-facing denial is not established.
- **Uncertain:** `briefing.rs:66-69` permits only User to read the return briefing, introduced in `ed79ca639` (#303). GOAL 10 specifies a user briefing but does not explicitly prohibit agent reads; current Runtime supplies User, so an effective denial is not established.
- **Uncertain:** `work_lifecycle.rs:189-203` limits task execution input to User. The extraction is `da5ac2be0`; earlier policy origin and whether other delegation paths make this restrictive remain unverified.
- **Justified:** `work_lifecycle.rs:10-16` requires explicit User work acceptance, as required by DECISIONS. `away.rs:28-32` and `decision/commands.rs:293-298` enforce the user-controlled Away switch and prevent automatic answers while it is off, per GOAL 10.
- **Justified integrity:** `pending_messages.rs:130-155` checks sender run ownership and target membership; `todo.rs:95-102` checks owner and live run. These prevent impersonation and wrong-target writes, consistent with P2-51.
- **Not an effective lead-only gate:** `todo.rs:30-41` limits a Seat actor's ordinary API to itself, while User can read an authorized project; origin `bedcb0c93` (#503). `todo.rs:58-70` and `crates/runtime/src/team_composition/reads.rs:410-420` also allow another validated project run owner to read a seat plan. The `for_project_lead` name is stale.
- **Uncertain limits:** `decision.rs:13,114` caps authorized projects at 10,000; `todo.rs:90-94` and `crates/core/src/todo.rs:6` cap a serialized plan at 1 MB. Origin and necessity were not established; assess against GOAL 20 without assuming either is an authorization gate.

### Runtime and tools

Reviewed at `e9cc76564`; paths below are under `crates/runtime/src` unless stated otherwise.

- **User choice:** GOAL 10 and DECISIONS reject a general per-action approval or ask-first gate for ordinary work, including shell and configured MCP. `tool_dispatch.rs:48-107,236-353` applies identity, scope, schema and cancellation checks, not an interactive approval. Configured `PreToolUse` hooks may deny or transform calls (`hooks.rs:327-358`, `hook_runtime.rs:282-300`); hooks are an intended capability, not a default permission screen.
- **User choice:** `project_file_read/paging/tests.rs:160-178` accepts parent, absolute and symlink paths under the default OS-user file scope. DECISIONS makes the optional project-root limit default-off and planned; do not describe current file tools as a sandbox.
- **Narrow privacy controls, P3-24:** `project_shell.rs:295-332` provides a bounded environment, `bounded_process.rs:67` clears the inherited environment, `crates/providers/src/route.rs:47-70` redacts route Debug output, and `web_fetch.rs:23-27,133-164` rejects credential-bearing URLs and filters targets. These do not universally sanitize arbitrary tool output. `crates/app/src/transcript/presentation/tool_calls.rs:217-254` can expose arbitrary results despite the broad `docs/RUST.md` secret invariant; do not claim universal protection.
- **Technical boundary:** process cancellation and timeout kill process groups; `bounded_process.rs:431-455` and `tools.rs:509-515` disclose that descendants using `setsid` may escape. Foreground shell has no timeout unless supplied (`project_shell.rs:53-63`). Fixed-executable bounded processes and environment filtering are safety boundaries, not interactive approval gates.
- **Uncertain limits, possible GOAL 20 gap:** `shell.rs:12-14,58,205-233,415-420` limits active shells to 128 and retains a 64 KiB output ring; older bytes are marked as a gap but cannot be recovered by cursor. GOAL 20 requires visible and continuable truncation; assess that mismatch. `hooks.rs:10-11,235-242` defaults hooks to 60 seconds with a 24-hour maximum and 64 KiB output. The exact numeric origins for those limits were not established; do not remove them blindly.
- **Bounded and disclosed:** `web_fetch.rs:23-27` limits input to 2 MiB, output to 80 KiB and duration to 30 seconds, alongside local-target protections. `project_file_read/paging.rs:9-10,31-56` uses 64 KiB continuation pages with version and offset; `project_search.rs:199,282-299` skips files over 1 MiB and reports them. Recheck that continuation and disclosure meet GOAL rather than assuming a cap is an approval gate.

### Settings, visual verification and release

Design reviewed `a81bdce36`; classification of audit-only requirements is not a decision to remove them.

- **Justified:** GOAL and AGENTS require screen specs, independent comparison with approved designs using actual app evidence, proportionate checks for focused fixes, keyboard and focus states, confirmation of agent-supplied URLs and paths, scratch test data, and no silent deletion. Report unobserved accessibility behavior rather than assigning a numeric score.
- **Justified:** GOAL and DECISIONS limit manual team controls to seat provider/model, require no ordinary-work approval list, protect credentials from transcripts and errors, and require local voice without silent upload. A model download requires an explicit user action.
- **Audit-authored, authority uncertain:** P3-20 asks for representative Settings captures, relevant keyboard and accessibility checks, and restoration of the last Settings page. No GOAL requirement for persistent last Settings page was found; #3433 preserves the page during the view lifetime, not demonstrably across restart.
- **Audit convention:** P3-20 frame classifications distinguish approved, proposed and obsolete work; GOAL does not independently require owner approval of each frame. The previously held Voice states were subsequently approved in the shared snapshot according to the operator; individual later error-copy adaptations were not separately illustrated.
- **Design-authored, uncertain:** provider marks were omitted over vendor trademark concerns, documented in `docs/design/screens/settings-shortcuts.md`. The design frames show marks; no GOAL or DECISIONS prohibition was found. Assess actual licences and the approved design rather than treating the concern as an automatic gate.
- **Design choice, now implemented:** an empty or incomplete Voice model folder has no removal control; the explicit Download again click replaces it, and only an incomplete model that carries Hull's own NOTICE.txt (or an empty folder), after the new one is downloaded and verified (#3522 installer). Links, plain files and model-named files with no Hull NOTICE.txt are left untouched and shown that way from first render. Nothing is removed on page open.
- **Script limitation:** `scripts/ui-capture/capture.sh:66-77` rejects unsigned and ad-hoc binaries. This is not a blanket signing gate. The user directs use of the existing shared signer when available and already authorized, without Keychain prompts or new credential authority; use another safe scratch route or report a concrete blocker if unavailable. An unlocked desktop can be a real environment constraint, not a universal approval rule.
- **Corrected assumptions:** absence of an accessibility-tree ref alone does not establish a product accessibility defect; a signing requirement for P3-18 review and a 45px density requirement were retracted. Native interaction and actual design parity still require evidence.
- **Applicable scope:** #3433 Settings and #3434 Hull welcome are material screen restructures and need independent comparison against approved designs and actual behavior. #3424 existing overlays, #3456 rail spacing and the #3543 Voice install card are focused changes; use proportionate evidence. P3-17, P3-18, P3-20 and P3-23 retain their own open behavior until demonstrated.
- **Approval supersedes stale labels:** the user approved all designs in saved snapshot `6a3ec08b2d07e63011384e2c09f19145197b593106e06b8efc23faaa05008eb6`, including saved Voice install, first-run and rail examples called proposed above. This does not prove implementation parity or approve later separately authored error copy, and does not revive explicitly obsolete hidden compaction summaries.
- **User choice:** #3454 replaces the earlier local-build-only release restriction with labelled ad-hoc, non-notarized prereleases. Verify each artifact against its own source SHA and applicable CI, not an unrelated newer main run.

### Team process

Process review at `e9cc76564`; current GitHub policy APIs returned 403, so server-side protection cannot be inferred from local text.

- **Required:** CI runs fmt, strict Clippy, full `scripts/check` and workspace nextest; main downloads require successful CI for the exact source SHA and immutable release tags. Clean-install core-loop evidence is an alpha acceptance requirement, not a prerequisite for unrelated source review or artifact inspection.
- **Uncertain review enforcement:** DECISIONS says one review while AGENTS calls review advisory; the user explicitly requested independent review. Branch-protection and ruleset APIs returned 403, so actual server-side approval requirements are unverified. Honor real protections without inventing a GitHub approval.
- **Stale queue holds:** #3444 is merged despite a retained release hold; #3424's integration row cites an older head; #3335 was merged despite old slot wording. #3447's test-only repair row is blocked on its own green CI even for further investigation; verify that dependency rather than extending it to all work. Reconcile each against current evidence.
- **Stale signing recommendation:** the old Developer ID decision request and audit signing recommendations do not gate the user-authorized ad-hoc prerelease. Developer ID and notarization remain distinct product choices, not silently completed.
- **Removed invented hold:** a blanket freeze on independent merges while main CI was red appeared in `~/.config/openrig-pi/teams/hull/landing-policy.md`; it was removed after the user requested an inventory. Exact-head required CI and independent review still apply. Investigate main failures and revert causally implicated changes when warranted.
- **Superseded:** the old local-build-only release restriction was replaced by the user's authorization for ad-hoc main downloads in #3454. The team culture was corrected; published artifacts still need source-SHA and applicable CI verification.
- **Corrected:** a lead-only Away profile hold was withdrawn after the user clarified that Away profile context is intended for all seats. #3451 implements that behavior; no new provider or seat distribution restriction was authorized.
