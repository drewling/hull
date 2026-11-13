# Hull alpha audit: the complete change list

Pinned tree: `4887c8c3a`. Eight areas were audited and each finding was verified independently. Where a reviewer revised a finding, the revised severity and fix are used. Findings the reviewers added are included. Nothing was refuted. Every finding ID appears once below, and duplicates across areas are merged into one item that keeps all their evidence.

---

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

`projects(root NOT NULL)`, `pods`, `seats` (model, max_turns, working_dir, lifecycle, last_active_at, todo_json, context_start_seq), `missions`, `slices`, `tasks` (state queued|claimed|running|blocked|done|cancelled, owner_seat, handed_off_from, done_condition, outcome, evidence_json, accepted_at, wake_at, routine_id), `runs` (state running|done|failed|cancelled|interrupted, model, attempt integer, started_at, ended_at, routine_id, error), `messages` (run_id, seq, seat_id, created_at, json), `pending_messages`, `usage` (real columns), `decisions` (one mutable row each, with routed_to_seat), `routines` (next_due_at), `away_intervals` plus a `settings` singleton, `user_profile` plus optional history, `user_evidence`, `activity` (IDs and a short summary only), `drafts`, `undo_files` (only if CLI undo stays), and `portable_definitions`. Each `CREATE TABLE` carries a `-- GOAL n` comment.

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

1. File writes are serialised per project, using a plain per-project mutex.
2. File writes are atomic (temp file plus rename).
3. A tool call from an interrupted run, or from an attempt that already dispatched a tool, is never re-dispatched automatically. Fallback only retries an attempt that dispatched no tool.
4. Secrets never reach transcripts, logs, error text or headers.
5. Escapes outside the project root and through symlinks are rejected.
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
- Evidence: `src/host_config/provider_routes/acceptance.rs` and `src/fallback_shutdown_regression.rs` are test-only files that supply most of the runtime's "53 prod unwraps". `lib.rs:447-448` has a duplicated `#[cfg(test)]` and test hook fields in RuntimeInner. `app_tool_flow.rs` (877 lines), `bootstrap/fixtures.rs` and `cli/pipe_foreground_tests.rs` (566 lines) are test-only but look like production. There are 144 `#[cfg(test)]` in app production files, 18 `*_for_test` fns, and 6 fault hooks in `project_event_subscription.rs:30-73`. RuntimeHostData has 5 cfg(test) fields. `PROJECT_PAGE_SIZE = if cfg!(test){2}` sits at `shell.rs:55`. Env names include `HULL_F5C_*`, `slice05-*`, F5b and Slice04. `tests/user_model_learning.rs` is an `#[ignore]` private-data eval. `openai_siwc.rs:33-35` reads `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN` in production, and `shared.rs:24,205` has a cfg(test) task_local.
- How: move test-only files to `tests.rs`, `tests/*.rs` or `test_support.rs`. Replace hooks with public-API tests using ScriptedProvider (P2-36). Rename ticket codes to behaviour names. Move the eval to `evals/` as `user_model_predicts_held_out_answers`. Replace the Keychain-disable env var with one `--profile` or `HULL_KEYCHAIN_SERVICE_SUFFIX` that namespaces every Keychain service. Rename `user_model/mod.rs`.
- Depends on: P2-36 for the hook rewrites.

**P1-09 Away: the app answers ordinary questions as the user would**, blocker, build, M
- Evidence: GOAL 10 and DECISIONS (2026-10-25 Away and return) say the Away switch enables autonomous decisions (GOAL 8: the app can take care of things while the user is away), but no production caller exists. `project.ask_user` always ends the turn waiting (`tool_turn.rs:191-200`), the Hull lead has only `list_projects` and `send_message` (`tools/host.rs:22`), and `AnswerOrigin::Automatic` is constructed only in tests; Store validates it only while Away (`decision/commands.rs:266-270`). The profile never reaches a prompt.
- How: while Away, route an ordinary waiting question to the lead that asked for it (or the Hull lead) with the bounded, labelled untrusted profile as context, and give that lead one answer tool that records `AnswerOrigin::Automatic` with its basis through the existing continuation transaction. Risky, destructive or unclear questions stay in the Inbox. The return briefing already lists decisions and basis. Reuse the existing seams; no new subsystem.
- Accept: with Away on, a question from a seat is answered by the lead without the user, the seat continues, and the briefing shows the decision and basis; with Away off it still waits in the Inbox.
- Depends on: P2-12.

### Phase 2: rewrite and collapse

#### 2a. Store hot paths and store replacement

**P2-04 Replace the fat event journal with a slim activity log and real columns**, high, rewrite, XL
- Merges: STORE-03, STORE-19, STORE-22, STORE-30, STORE-M6, ARCH-02.
- Evidence: there are 41 tables, 54 DomainEvent variants and 130 `append_event` sites. Full Message and outcome payloads are duplicated into events (`transcript.rs:49-63`, EffectSettled, UsageRecorded). CHECK constraints `json_extract` scope and actor and hardcode the lead UUID (`current_schema.sql:31-45`, `:174-191`, `:240`, `:271`). The briefing replays payload JSON (`briefing.rs:81-113`, `projection.rs:343`). One Mutex<Connection> serialises O(history) reads ahead of every write.
- How: replace one table group at a time behind the Runtime API, in the order effects/runs, work, decisions, routines, user model. Each PR moves the data its readers borrow from events into columns, then removes its event variants. End state: the roughly 19 tables in section 2, plus `activity(id, at, project_id, seat_id, kind, ref_id, summary_json)` for briefing and history only. The briefing is three queries (activity in the window, decisions the lead answered, open items). Identify the Hull lead by `project_id IS NULL AND role='lead'` with a partial unique index. Lower the mutex-hold warning to 100ms in debug, and add one 50k-event test asserting that `transcript_page`, `away_policy` and history load in under 20ms. Gate with the CREATE TABLE ratchet.
- Depends on: P2-03. The table-group items below run inside this.

**P2-05 Hull chat becomes a seat on the shared harness (app switch)**, blocker, rewrite, M
- Merges: UX-02, APP-16.
- Evidence: the runtime side is done. `Runtime::send_to_seat(SeatId::HULL_LEAD, text)` runs the Hull lead through the shared loop as a Host run with normal transcripts, host tools `list_projects` and `send_message`, and `prompts/hull_lead.md`. The app still renders a separate chat from `host_conversation_turns` and `host_conversation_draft` with its own renderer (`hull_conversation/render.rs`: prompt, reply and status only, with no tool, delegation or question rows), its own find and copy, its own broadcast and 4 generation counters, about 4.8K LOC. `hull.md`'s delegation strings have zero matches in code.
- How: `HullConversationView` wraps `TranscriptView::new(SeatId::HULL_LEAD, TranscriptChrome::None)` with the composer and `send_to_seat`; read the Hull lead's runs through the same seat transcript queries as any seat (a Host run has no project, so those reads need a host form). Replace the draft table with `drafts(seat_id PK, text, revision)`. Move `find.rs` into `transcript/` so both chats get Cmd-F. Delete `host_conversation*` (runtime and store), its 2 tables, `HostConversationStreamEvent`, the host broadcast, `hull_conversation/{render,turns,send_tests}.rs`, `runtime_data/hull_conversation.rs` and `render_turn`. About -3.5K LOC, with hull_conversation at about 900.
- Depends on: none.

**P2-09 Decisions: one mutable row per question**, high, rewrite, L
- Merges: STORE-08, ARCH-19.
- Evidence: `decision_snapshots` is keyed by `(decision_id, cursor)` with an FK to events (`current_schema.sql:9-19`). The inbox query uses an as-of `MAX(cursor)` correlated subquery (`decision/queries.rs:43-52`). DecisionBlockerPin and expected_revision appear on every command. The store family is about 2.1K LOC.
- How: `decisions(...)` with `routed_to_seat`. Escalation is an in-place update (GOAL.md:38 escalation is kept). Answering sets the answer and the asker task's `wake_at`. History comes from activity rows and `before_id` paging. Delete the snapshots and the inbox, history and outbox cursors. Store target about 500-800 LOC.
- Depends on: P2-04.

**P2-10 Seat state as columns**, medium, simplify, M
- Merges: STORE-11.
- Evidence: `seat_lifecycle`, `seat_turn_limits`, `seat_todo_plans` and the `model_route_current/pending/revision/outcome` columns (5 outcomes) total about 1.7K LOC.
- How: put these on seats: `model`, `max_turns`, `working_dir`, `lifecycle`, `last_active_at`, and `todo_json` validated by the existing `core/todo.rs` type (one active item). Read the model at turn admission. About 350 LOC.
- Depends on: P2-04.

**P2-11 Routines and the scheduler: one flat table and one loop owned by the runtime**, high, simplify, L
- Merges: RT-25, STORE-12, STORE-13, ARCH-07, ARCH-18.
- Evidence: runtime has `routines.rs` (771), `routine_scheduler.rs` (407), `routine_scheduler_task.rs` (292), `tools/routine.rs` (791) and `wake_runtime.rs` (656), about 2.9K. Store routines are about 3K, with 11 occurrence dispositions and 3 `json_extract` indexes. `wake_intents` has attempts, backoff and `attempts_exhausted`, with continuation_context carrying answer context. There are three loops: app `wake_consumer.rs` (5s poll, plus 792 test LOC), `cli/pipe.rs:332-356` (its own 30s retry), and the SchedulerClock task. `lib.rs:191` publicly exports the backoff policy.
- How: use `routines(id, project_id, seat_id, prompt, schedule, tz, paused, next_due_at, last_run_id, deleted_at)` plus `runs.routine_id`. One runtime scheduler started by `Runtime::start` on the handle it is given, driven by Notify plus `sleep_until`. On each tick, in one transaction: create a task for each due routine (missed occurrences collapse into one run), advance `next_due_at`, dispatch tasks whose `wake_at` has passed, and compute "due" seats with one query. Wake context becomes `pending_messages`. Keep the DST rules. Delete `wake_intents`, `occurrence_*`, `wake_consumer.rs`, the CLI loop, the public backoff API and SchedulerClock. About 900 LOC runtime and about 500 store.
- Depends on: P2-13.

**P2-12 Profile scheduler publication**, high, verify, S
- The global profile and bounded evidence replacement landed in #3165 (`c0e4b5c9`), including pause, Reset, Forget, guarded rewrites and the eight-evidence scheduler. Existing tests observe scheduler dispatch and cancellation, and separately test direct rewrite publication and revision conflicts; they do not observe scheduler-driven publication end to end.
- Exercise eight authoritative answers through the public Runtime, observe one bounded provider rewrite and the resulting durable profile, including stale/reset safety. Editable prose and Settings placement remain in P3-09.

**P2-13 Event delivery: one runtime event stream, no durable cursors in the UI**, high, simplify, L
- Merges: RT-15, STORE-21, APP-12, ARCH-10, ARCH-M4.
- Evidence: there are broadcasts for provisional, admitted and host_conversation (`runtime_builder.rs`), plus `tool_activity`. ProjectEventSubscription and ProjectListEventSubscription poll every 250ms under the store mutex. App `project_list_events.rs` (587, `load_consistent_project_window`), `project_events.rs` (671) and its tests (737) depend on this, as do 58 EventCursor uses and "Cursor" in 553 places. Lagged is handled four different ways. `runtime_data/bootstrap/seat_message.rs` ignores Lagged while waiting for admission and falls back to completion.
- How: send_to_seat and start_work return a RunHandle with an mpsc of that run's deltas. Add one `broadcast<RuntimeEvent{ProjectChanged, SeatChanged, RunStateChanged, InboxChanged}>`. On Lagged, the only rule is to re-read the snapshot. Delete ToolActivityRegistry, the admitted and host channels, `project_events` and `project_list_events` in both crates, and every cursor type except `before_id` paging for transcripts and decision history. About -3.5K LOC.
- Boundary: Runtime already exposes `subscribe_run_admitted` and queued `SeatMessageDelivery::Queued.started`; defer a unified per-intent handle until the P2-14 pop-to-active admission boundary is publicly observable.
- Depends on: P2-14.

**P2-14 Intent-level Runtime API; the app stops orchestrating**, high, rewrite, L
- Merges: APP-02, ARCH-09, APP-M02, APP-M05.
- Evidence: `runtime_data` is 14,154 LOC. `runtime_data/bootstrap/seat_message.rs` spawns message delivery and races `subscribe_run_admitted` against completion with a multi-field filter; `runtime_data/bootstrap.rs:550-712` handles work-start dispatch. `ProjectRuntimeContexts` (`runtime_data/bootstrap/project_contexts.rs`) stores project contexts and a separate recovery-issues map. `read_admission.rs` (210) is a 4-slot gate that doubles as drain-on-shutdown. Dropping a gpui Task does not cancel the tokio read (`transcript.rs:11-19`). Prompt-command expansion exists only in the app (`bootstrap/prompt_commands.rs`).
- How: each surface keeps one tokio host (the app's `runtime_host.rs`, like `zed/gpui_tokio`). `Runtime::start(handle, data_dir)` provides intent methods (`send_to_seat`, `start_work`, `answer_decision`, `set_away`, ...), and the runtime picks IDs and owns the multi-project host. Wrap `executor.spawn` in an AbortOnDrop JoinHandle (about 15 LOC). Replace `read_admission` with a TaskTracker. Move slash-command expansion into the runtime send path. App ProjectModel, SeatModel and InboxModel are gpui Entities. Target `runtime_data` about 3-4K LOC.
- Boundary: a per-send handle needs a public pop-to-active barrier; revisit it with P2-43 shell and Runtime facade reshaping.
- Depends on: P2-17.

**P2-15 The Runtime facade stops leaking Store**, medium, fix, M
- Merges: APP-03, ARCH-12.
- Evidence: `runtime/src/lib.rs:171-190` re-exports Store, StoreError, CommitReceipt and about 80 Input, Page and Cursor types. The app matches StoreError at `runtime_data/decisions.rs:29-42`, `:268-276` and `bootstrap.rs:875`. App tests open Store directly (`project_events.rs:57`, `new_work.rs:1111,1276`, `todo.rs:66`, `app_tool_flow.rs:314`).
- How: add `RuntimeError::kind() -> {NotFound, Conflict, Unauthorized, Unavailable, Invalid}` and DTOs. Drop the store re-exports. Provide `hull_runtime::test_support::open_temp_runtime()` behind a feature. Add a CI deny list for `hull_runtime::Store\b|StoreError|DecisionInboxCursor|EventCursor` in crates/app.
- Depends on: P2-14.

**P2-16 CommandId and revision CAS only where a user edit can race**, medium, simplify, M
- Merges: RT-09, STORE-18.
- Evidence: `CommandId::new()` appears 202 times in runtime and 220 in app, and is 1,134 references overall. There are 73 expected_revision, 58 control_revision and 59 RevisionConflict references, 22 `revision` columns and 19 pinned `cursor<=` reads. The legitimate uses are the events correlation id, routine occurrence UNIQUE and the app's pending routine command (`routines_view.rs:281-300`).
- How: mint a CommandId once in the app only for user commands held across a pending state (routine create and run-now, decision answer, seat message). Do read-modify-write inside one Store transaction. Keep CAS for drafts, routine edits and the profile, each with a comment naming the race. Use plain keyset paging. About -1.4K LOC.
- Depends on: P2-04.

**P2-17 Cancellation and shutdown: one token per run, one TaskTracker**, high, simplify, M
- Merges: RT-06, RT-16, ARCH-13.
- Evidence: ActiveRun (`lib.rs:320-333`) has 6 atomics, a Notify and a Mutex plus an AsyncMutex. `cancel()` is about 70 lines of lock juggling (`runtime_lifecycle.rs:191-330`). There are RunReservation, CancelWaiterGuard, an admission_gate, `begin_public_operation` at 92 sites, and Weak-map gates for project context registration and writes. StoreWorkerPool puts a semaphore of 4 in front of one `Mutex<Connection>` (`store_workers.rs:9-60`, `call`/`call_inner` pass-through).
- How: `ActiveRun { token, owner, project, done }`. `cancel` calls `token.cancel()` and awaits `done`, and the loop persists the terminal state once. Wrap only generate, the seat-message worker and the scheduler in a `tokio_util` TaskTracker, then on shutdown close it, wait, and drop the last `Arc<Store>`. Store calls become `spawn_blocking`. Keep a per-seat busy set. Delete StoreWorkerPool, reservations, gates, `fallback_shutdown_regression.rs` and the cfg(test) hooks. About -800 LOC.
- Depends on: none.

**P2-18 Undo: single-phase, out of the Store, or git**, high, rewrite, M
- Merges: RT-11, STORE-15.
- Evidence: `tool_dispatch.rs:120-130` checks pending mutation snapshots before every dispatch. `project_mutation_rounds` and `project_mutation_snapshots` store BLOBs with pending and installed states and retention pruning. The store does project file IO with tempfile (`project_mutation.rs:32-75`). A pending snapshot blocks startup (`startup_reconciliation.rs:115`). The store side is 1,010 LOC. `hull undo` (`cli.rs:285-297`) runs in a separate process.
- How: move file writes into the runtime tools and keep atomic temp-plus-rename (invariant 2). Then either drop undo and the CLI subcommand (git is the undo, Q6), or keep one `undo_files(seat_id, path, before, turn_id)` overwritten every turn, with no pending state, pruning or gate. Remove `tempfile` from hull-store.
- Depends on: owner (Q6).

**P2-19 Portable project definitions without a hash-CAS mirror**, medium, simplify, M
- Merges: STORE-16, RT-M05.
- Evidence: Runtime `project_definition.rs` uses one shared file cap and Store keeps per-entity source pins without a manifest-hash mirror. Runtime still has about 551 production lines and Store about 682, including duplicate graph validation and transactional comparison of the existing graph, root and source pins.
- How: parse the manifest, read the referenced files with the single file cap, and insert in one transaction. Use one optional `definition_files(project_id, path, hash)` if change detection is needed. About 350 runtime and 200 store LOC.
- Depends on: none.

**P2-20 StoreError down to about 12 variants**, medium, simplify, M
- Merges: STORE-20.
- Evidence: `lib.rs:163-410` has 106 variants with slice jargon ("W2a work intent", "owner fence is stale"). The runtime matches individual variants (`ask_user.rs:414`, `team_composition/reads.rs:185,304`).
- How: shrink the enum alongside each table-group deletion, update the runtime matchers in the same PR, and finish at NotFound, Conflict, Invalid, Busy, AlreadyRunning, SchemaMismatch, SqliteTooOld, Sqlite, Io, Serde, Poisoned and Caused. Add a CI count of 15 or fewer.
- Depends on: P2-04.

#### 2b. Harness engine

**P2-23 One Tool trait, one short dispatcher, and simpler read-before-edit**, high, rewrite, L
- Merges: RT-04, RT-10, RT-M01.
- Evidence: ToolBackend (`tools.rs:213`) has 34 variants, and `dispatch_tool` (`tool_dispatch.rs:110-870`) is a 760-line else-if chain with two allows, so adding one tool touches 7 files. Authorization (MCP project scope `:302-316`, lead-only team tools `:422-444`) lives in that chain. Read receipts are one-shot and only valid for the next round (`project_edit.rs:21-60`, page-scoped `:29,188-206`). The edit tool streams page-scoped replacements through its own line-ending engine (`:382-705`, 864 LOC).
- How: `RuntimeTool { name, schema, execute(ctx, args) }`, with one file per tool family under `tools/`. Invocation context supplies project, root and target data; it never authorizes by caller role. Dispatch runs pre-hooks, executes, runs post-hooks and appends the result, in at most 150 LOC. MCP resolves its configured server from the selected project. Read-before-edit becomes `HashMap<(SeatId, PathBuf), ContentHash>` set on read (a paged read records the whole-file hash) and on write. An edit fails with "file changed since you read it" when the hash differs. Edit reads the whole file under the cap, does an exact unique match with one normalized fallback, applies the dominant line ending, and writes atomically (about 250 LOC). All tools together come to about 5K LOC. Add an AGENTS rule: "a tool is one file plus one registration line".
- Boundary: the dispatcher remains about 712 lines with live authorization, hook and effect checks; paged reads authorize only seen pages, so revisit the rewrite with P2-14.
- Depends on: none.

**P2-51 One seat kind and one common tool set**, high, simplify, M
- Evidence: lead-only schemas are filtered in [generation_inner/setup.rs:95-160](../crates/runtime/src/generation_inner/setup.rs#L95-L160) and denied again in [tool_dispatch.rs:127-140](../crates/runtime/src/tool_dispatch.rs#L127-L140). Store repeats designation checks in [team_composition.rs:352-371](../crates/store/src/team_composition.rs#L352-L371), [project_lead_work.rs:111-121](../crates/store/src/project_lead_work.rs#L111-L121), [work_creation.rs:67-79](../crates/store/src/work_creation.rs#L67-L79), [routine.rs:178-203](../crates/store/src/routine.rs#L178-L203), [todo.rs:59-83](../crates/store/src/todo.rs#L59-L83) and [run_queries.rs:120-139](../crates/store/src/seat_view/run_queries.rs#L120-L139). Hull tools have a separate catalog and dispatcher in [tools/host.rs:22-90](../crates/runtime/src/tools/host.rs#L22-L90); Away answers are Hull-only in [away_decision.rs:21-31](../crates/runtime/src/tools/away_decision.rs#L21-L31). Profile context is lead-filtered in [provider_dispatch.rs:39-69](../crates/runtime/src/provider_dispatch.rs#L39-L69). Project file, shell and MCP dispatch resolve project context in [tool_dispatch.rs:190-229](../crates/runtime/src/tool_dispatch.rs#L190-L229).
- How: Hull chat, the designated project seat and workers are one seat kind with one tool catalog and dispatcher. Remove `requires_project_lead`, lead-based schema filtering and dispatch denial, `active_project_lead_matches`, and lead-authorized team command/query APIs. Replace them with run-owner-validated commands and queries, retaining transactional project membership and target checks. Put project listing, cross-project messaging and decision answers in the common tool catalog; remove the Hull-only answer check. Context supplies project, root, configured MCP/provider routes and decision IDs as data, not role permission. Keep the default lead prompt and recipient routing for proactive coordination, but neither grants extra authority. Keep seat labels as identity and UX.
- Scope and safety: Host project listing and cross-project messaging have no inherent role restriction; make them common tools with explicit project and seat targets. Project file, shell and MCP capabilities are also common; select the target project/root/server from invocation data for any seat. Keep path traversal, symlink and project-root checks and the existing app OS identity for shell execution. Keep provider credentials in Runtime and never return them to tools or transcripts. The profile is a relevance and privacy choice, not a capability gate; offer the same bounded, labelled, untrusted user context to any seat when relevant, or omit it by user choice. Every seat can use the Away-answer tool; keep the global Away setting and Store checks for the open decision, revision, option and continuation. "Ordinary, low-risk" remains prompt guidance, not a role gate.
- Accept: Public Runtime tests show Hull chat, a designated project seat and a non-designated worker receive and invoke the same team, project-list, cross-project messaging, file/shell/MCP and answer tools. Verify project/root/server targets resolve from context, root escapes are rejected for every seat, and credentials never appear in tool output or transcripts. Away off rejects automatic answers; Away on lets any seat answer a valid open decision and resumes its continuation once. Store rejects wrong run owners and invalid project/decision targets without designation checks.
- Order: Consolidate Store commands and reads first, retaining run-owner and project-target validation; unify Runtime tools and replace role-gate tests second; then make profile context a relevance/privacy choice. Keep the default lead prompt and routing as preferences. This supersedes P2-23's caller-role scopes. No authorization framework is needed.

**P2-24 One agent loop; lib.rs back to a facade**, high, rewrite, L
- Merges: RT-05, ARCH-14, RT-M02.
- Evidence: `generation_inner.rs:35-902` has 31 `let mut` flags. `generate()` takes 21 positional arguments with runs of None and false, and passes a placeholder route (`generation_commands.rs:34-56`). Admission and activation are spread over about 16 files totalling about 5.2K LOC. `lib.rs` (957) holds ActiveRun, QueuedSeatMessages, RuntimeInner, the fallback predicate (`:237-245`), the submit match and constants.
- How: `TurnRequest { seat, project, messages, route_plan, tools_enabled }`, `agent_loop.rs` (about 1.2K LOC) and `fallback.rs` (about 150). Keep `turn_loop.rs` and QueuedSeatMessages (GOAL 5). `lib.rs` keeps the facade only (about 150 LOC), with `runs.rs` and `seat_messages.rs` split out. The engine core is about 2.5K LOC.
- Depends on: P2-17, P2-25, P2-16.

- Depends on: none.

#### 2c. Tests

**P2-37 Deterministic tests instead of wall-clock polling**, medium, rewrite, L
- Merges: TC-12.
- Evidence: Four transcript cases remain: `crates/app/src/transcript/tests/history.rs::{reopened_short_history_loads_three_runs_in_chronological_order,scrolling_up_loads_older_runs_after_reopening,hull_lead_history_shows_project_free_transcript}` and `crates/app/src/transcript/questions/tests/continuation.rs::answering_a_project_seat_question_in_its_transcript_continues_once`. The multi-thread Tokio attempt panicked because GPUI's test scheduler was used from the wrong thread. Current-thread run `4ce9253e-36f1-47cf-b0c5-e4dd5e9c5083` failed all four: three `wait_for_view` calls timed out after five seconds; the continuation editor bounds remained absent after render, `run_until_parked`, and a second render. The four cases need a readiness signal that the view does not expose.
- How: use gpui's `run_until_parked` and `advance_clock`, a paused tokio clock, and channels. Keep one `eventually()` per crate for subprocess tests. Add `disallowed-methods` for `thread::sleep` and `tokio::time::sleep`. Drop `--test-threads=2`.
- Depends on: P2-36.

**P2-39 Delete the tests that pin removed machinery, in the same PR as the machinery**, high, delete, L
- Merges: RT-24, STORE-26, APP-21, TC-15.
- Evidence: runtime has about 31.5K test LOC across 9 binaries, with 91 names about uncertain, reconcile, replay or admission. Store has 10,661 test LOC and 152 tests, including 10,001-event and 1 MB replay tests and `transaction_replay.rs` (430). App has about 32K test LOC (`routines_view/tests.rs` 889, `wake_consumer/tests.rs` 792, `project_events/tests.rs` 737). In total 83 test names guard admission, cursor or revision behaviour.
- How: this is a sequencing rule, not a keyword purge. Each Phase 1 and 2 PR deletes its own pinning tests. Keep outcome tests: a run completes, cancel stops work, restart marks the run interrupted and does not re-run the tool, an answered decision resumes work, single-instance, fallback on 429, compaction, read-before-edit, hook veto, routine wake and pipe mode. Move inline test modules over 150 lines into sibling `tests.rs` files. Targets: runtime about 6K, store about 2K, app about 10K test LOC.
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

**P2-46 Assess remaining gpui-component 0.8.0 widgets**, high, simplify, M
- Merges: APP-13, UX-16, UX-M1.
- Evidence: command, list, virtual_list, questionnaire and speech remain unassessed for Hull's existing flows; diff is tracked by P3-04. Empty, Skeleton, Sidebar, MessageScroller, Settings, TitleBar, tabs, dialogs and notifications received source-level keep verdicts in PR #3167.
- How: assess the remaining widgets against existing behavior, accessibility and net-deletion parity; adopt only where evidence supports it, otherwise record a keep verdict. Keep Hull's branded spinner per DECISIONS.
- Depends on: none.

**P2-47 View code out of the data layer**, high, split, M
- Merges: APP-05, UX-20.
- Evidence: `runtime_data/bootstrap/runtime_host.rs` imports `gpui::Global`; the runtime host is still coupled to the app framework.
- How: keep views and user copy outside `runtime_data`, return typed states, and remove the host module's GPUI dependency.
- Depends on: P2-14.

**P2-50 Screen geometry out of the token file**, low, simplify, S
- Merges: APP-25.
- Evidence: 28 of the 73 constants in `theme.rs` are screen-specific. `shell.rs:34-42` imports 25 of them. There are 131 raw `px` literals.
- How: `theme.rs` keeps spacing, type, radius, colour and control heights, and geometry moves into each view. Extend the ratchet to count `px\([0-9]`.
- Depends on: none.

### Phase 3: the UX core loop

**P3-02 First-run path and one provider notice**, blocker, fix, M
- Merges: UX-03, UX-M3.
- Evidence: `no_provider_recovery_opens_settings` covers project-free startup before provider routes initialize; recovery loads two default OAuth profiles and exposes one Connect action that dispatches Settings. A real provider connection, message, answer and continuation remain unverified; QA did not sign in or send a model request.
- How: replace the composer provider-choice popover with one Connect button that opens Settings directly. Keep provider selection in the model picker, use Connect for provider actions, and leave Open folder independently available. Acceptance: a clean no-project/no-provider install can connect, send in Hull chat and continue without opening a project.
- Depends on: none.

**P3-03 Answer questions in the thread that asked them**, blocker, rewrite, M
- Merges: UX-04.
- Evidence: inbox questions render read-only in the transcript (`transcript/presentation.rs:511-571`), and answers exist only in `decisions_view/answer.rs`. Hull chat shows nothing. gpui-component ships `questionnaire`.
- How: build the answer block on `gpui_component::questionnaire` if it fits, otherwise move it to `components/answer.rs`. Render it under the question row in both chats, submitting through the same decision command. The Inbox stays as the aggregate view.
- Depends on: P2-05, P2-09.

**P3-04 Show edits as diffs**, high, fix, S
- Merges: UX-18.
- Evidence: there is no diff rendering anywhere in the app. edit and apply_patch show as generic tool cards. gpui-component ships `diff`.
- How: `gpui_component::diff::{DiffState, Diff}`, collapsed by default inside the `tool_calls.rs` row, with a patch synthesised for edit. About 80 LOC.
- Depends on: applied-diff bytes; patch fragments do not prove what was applied and deletes lack before-content.

**P3-07 New work: move scheduling into lead chat**, high, simplify, M
- Merges: UX-07.
- Evidence: The separate modal is gone; Cmd-N opens the project lead and Schedule is in the lead composer. Runtime one-off proof uses a ScriptedProvider and public scheduler admission/dispatch (#3172, #3181, #3183, #3182).
- How: A Schedule created from the project-lead composer fires through the mounted app wake consumer, observed natively with a scripted run in the app or a real provider.
- Depends on: P2-47.

**P3-09 "What Hull has learned" becomes a Settings section**, high, simplify, M
- Merges: UX-09.
- Evidence: `user_model_view/` is 3,333 LOC with a scope segment and Learn and Use toggles, both off by default (`core/user_model/controls.rs:3`, `render.rs:245-346`). GOAL 8 calls for no per-project gating.
- How: one "Learn from my answers" switch (default per Q7). Use follows away mode. One global profile with per-belief Correct and Forget. Move it under Settings. About 1.5K LOC.
- Depends on: P2-12.

**P3-13 Recapture README screenshots from the pinned build**, medium, fix, S
- Merges: UX-22.
- Evidence: screenshots show a sidebar "Needs you" list that no code renders and grey dots on idle seats (the code draws Running only). There is no Hull chat shot. They were last changed at `41630279a`.
- How: recapture with `scripts/ui-capture/dev.sh` in the order Hull chat with delegation, seat with tool rows and a diff, Inbox, palette. Put the build SHA in the caption.
- Depends on: P3-01 to P3-05.

**P3-14 Configurable idle setting (GOAL 11 gap)**, medium, fix, S
- Merges: none (gap recorded in the RT-08 review).
- Evidence: GOAL 11 asks for configurable idle shutdown. Seats have no per-seat process after turn end; the active run is released immediately. `SeatView.last_activity` derives from UUIDv7 run start as a best-effort display value and is not lifecycle authority.
- How: keep this open until there is a real per-seat resource to release, such as a per-seat provider or MCP session, or the owner rules that turn-end release meets GOAL 11. Do not add a setting that cannot shut anything down.
- Depends on: owner ruling or a real per-seat resource.

**P3-16 Model picker lists what the connected provider offers**, high, fix, M
- Evidence: the seat picker is Auto plus one entry per route in `provider-routes.json` (`model_picker/choices.rs`), and the default file seeds one model per provider, so a signed-in user sees two.
- How: list each connected provider's models (`providers/src/catalog.rs` plus its list endpoint when it has one); picking one not in the file adds it. Per-seat model stays the one manual team control (DECISIONS; not the P3-07 New Work picker). Accept: the seat menu lists the provider's models, a pick applies at the next turn and survives restart.

**P3-17 Rail items reachable by keyboard with a visible focus ring**, medium, fix, S
- Evidence: rail item, Away-on dot, footer inset and switcher placement changes merged in #3188 (`fb4f9527`). I inspected `/tmp/hd-core/dd01c.png` and `df01c.png`; both show the toggle tooltip, not seat roving. The lead supplied a 02:51Z designer report for build commit `d043fb5b` (artifact `a39e20a8`) describing a 4-seat fixture with collapsed rail at light 1280: Builder focus, Down x5 to Lead and clamp, Up x5 back to Builder, immediate first movement, and focus-ring tracking. This interaction is reported, not independently observed here, and the screenshots do not corroborate it. Still unverified: dark mode, 760px Escape/Tab/Space on a bundle launched via `open`, and the running-seat dot (no running fixture was observed).
- How: make the rail items focusable in the page Tab order (existing `HullRow` focus state) and keep Up/Down roving; one mounted key-path test.
- Accept: from the page, Tab reaches each rail item with a visible ring in light and dark at 760 and 1280; Enter/Space activates; Esc returns focus to the content.
- Depends on: none.

**P3-18 Shell polish pass: rail top inset, seat icons, chat column, one composer status**, medium, fix, S-M
- Evidence: from the first user trial of main 1185ea7a (designer native review of the trial bundle, light). (a) Rail: the first item (Hull chat) sits 2-6px under the title-row hairline, so the rail looks jammed against the top; #3166 changed shape and size, not the top inset. (b) Expanded sidebar: seat rows are plain text indented about 56px with no icon while the collapsed rail shows letter avatars and the project row has a folder icon; the Hull/Inbox, projects and seats groups have no gap between them. (c) Chat: the page title is left-aligned at the pane edge while messages, composer and notices share a centred column (max 720px in code), and the composer pill can stack up to three status lines (notice, chip row, error or Next). (d) Model picker: the popup is sound after #3134; the rough part is its placement and the stacked notices.
- How, existing primitives only: (1) `rail_item` gets a top inset of one rail gap (8px) and the same gap under the last item. (2) Reuse the rail seat avatar (`rail_seat_row`) as the leading 20px slot of the expanded seat row in `sidebar/rows.rs`, status dot unchanged, and one 8px group-gap token in `theme.rs`. (3) Align chat and seat page headers to the message column; one composer status line: notice or error or Next, never more than one visible. (4) Keep the model chip and move the provider notice into that single status line; no new picker.
- Accept: light and dark at 760 and 1280: the first rail icon has an 8px inset from the title row; every expanded seat row has an avatar and aligns with the project text; the header left edge equals the message column edge; at most one status line under the composer in each state; no regression of the P3-15, P3-17 and sidebar-collapse acceptance. Order: rail inset and seat avatars, then header and single status line, then group spacing, then model picker placement.
- Depends on: sidebar collapse (#3178).

**P4-03 Pre-release real-model smoke and the footprint check**, medium, fix, S
- Merges: none (release gate from the TC-09 revision and the keep list).
- Evidence: `smoke.sh` covers skills, commands, hooks, web, MCP and ask_user using API-key routes in a scratch store. The fixture verifies failed exits and answer results; the real-model run remains. `examples/footprint.rs` measures about 267 KiB per seat.
- How: both run as manual pre-release steps in the checklist, or from release.yml on the integrate runner. Fail if per-seat RSS regresses more than 20% against `architecture.md`.
- Depends on: issue #3000 (Developer ID).

---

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
- The context ring with cache hit rate, the 720px chat column, the compaction divider, one autonomy switch and no approval gates, the plain-wording and no-em-dash rules, cold independent scoring (with a smaller rubric), and the Cmd-K palette with no-match guidance.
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

**Build, signing, notarisation**
- [ ] Signed with Developer ID, `--options runtime`, a secure timestamp and minimal entitlements (audio input only).
- [ ] `notarytool submit --wait` succeeds and the ticket is stapled. `spctl -a -vv Hull.app` reports "accepted" on a machine that has never seen Hull.
- [x] Release binary loads no dotenv or `CARGO_MANIFEST_DIR` paths.

**Install and first run**
- [ ] A downloaded zip opens without a Gatekeeper override.
- [ ] First run reaches Hull chat, connects a provider, sends and continues without requiring a project; Open folder remains available (P3-01, P3-02).
- [ ] The README quick start works for someone outside the team.

**Data safety and restart**
- [x] Killing the app mid-tool and relaunching marks the run interrupted. The next provider request is well-formed, and the tool is not re-run.
- [ ] No secrets appear in transcripts, logs, error text or headers (grep test over a smoke run's data dir).

**Crash and error handling**
- [ ] `panic_log.rs` writes a bounded, redacted panic file. No `unwrap` or `expect` in production code (lint deny, P0-13).
- [ ] No unlogged `let _ =` on fallible calls. Provider errors show the provider's own scrubbed message.
- [ ] One plain message for runtime start failure, with expandable details. No internal vocabulary in user copy (P3-10).

**Performance budgets** (targets in architecture.md, measured by the footprint example and a 50k-event store test)
- [ ] Cold launch to first usable frame within the ADR-0007 target, measured by a tracing span.
- [ ] Per-seat RSS is no worse than the baseline of about 267 KiB per added seat plus 20%. Idle CPU is near zero, with no 250ms polling (P2-13).
- [ ] `transcript_page`, away state and chat history load in under 20ms at 50k events. No store call holds the mutex over 100ms in debug (P2-03, P2-04).
- [ ] Per-tool-call overhead has no extra DB round trips (P2-18).

**Capabilities (GOAL acceptance)**
- [ ] Hull chat delegates, shows delegation rows and answers questions inline (P2-05, P3-03).
- [ ] Inbox answer routes back. Away mode answers, logs its reasoning and shows the briefing.
- [ ] A routine wakes a dormant seat, and the result lands in the inbox or briefing (P2-11).
- [x] Per-seat and per-mission cost and cache hit rate are visible for the default models.
- [ ] `hull -p` pipe mode works headless. Voice dictation works with the `voice` feature on.
- [ ] The manual pre-release `smoke.sh` passes against a real model (P4-03).

**Docs and repo hygiene**
- [ ] About 9 maintained docs, link check green, no `missions/` and no ADRs (P0-17 to P0-19).
- [ ] README screenshots are recaptured from the release SHA (P3-13).
- [ ] CI green with PR tests, the ratchet script and the lint denies, and ratchet baselines no worse than at freeze.

---

## 6. Open questions only the owner can decide

| # | Question | Recommendation |
|---|---|---|
| Q2 | Which licence? | A permissive licence (MIT or Apache-2.0) fits the "others install it" alpha and the GPL look-only policy for references. Block release.yml until it is chosen. |
| Q3 | Get a paid Apple Developer ID for notarisation now? | Yes. Without it there is no alpha other people can install. |
| Q4 | Approve the gate bundle (PR nextest, ratchet script, staged lint denies, cargo-deny at release). After that, collapse staging and dev to main only? | Approve the bundle now. Keep staging and dev until PR test time is measured under about 15 minutes, then collapse. A merge queue is not available on a private personal repo, so manual owner merge is the gate. |
| Q6 | Undo: keep `hull undo` with a single-phase `undo_files` table, or rely on git? | Rely on git for alpha (GOAL 14 says "undo only if trivial"). Delete the CLI subcommand. Add a single-phase table only if users ask. |
| Q7 | Should user-model learning default to on? | On by default, with a visible off switch in Settings. "Use" follows away mode. A model that does nothing by default cannot deliver away mode. |
| Q8 | Keep the New work modal, or make Cmd-N focus the lead's chat with Schedule in the composer? | Make it the lead's chat. Schedule moves into the composer. Delete the modal once one-off scheduling is proven there. |
| Q12 | Hull chat home vs "Hull" naming: keep "Hull chat" as the sidebar label? | Keep "Hull chat" per GOAL, use "Hull" only for the app, and never name a demo project "Hull". |
| Q13 | Delete `docs/adr/` and fold still-true lines into DECISIONS, and remove `project.yaml` if OpenRig no longer needs it? | Delete the ADRs now (they actively defend machinery being removed). Leave `project.yaml` until the rig is confirmed to no longer read it. |
| Q14 | After the alpha tag, carry `user_profile` and `routines` across schema bumps? | Yes, with a plain SQL copy of those two tables (not a migration framework). Everything else may still start fresh. |
| Q15 | Keep the full shortcut recorder or editor for alpha? | No. A read-only list plus "Open keymap file". Rebinding still works through the file. |
| Q16 | Which CLI subcommands stay (`seat send`, `transcript`, `inbox`)? | Keep any subcommand referenced by scripts or the rig. Fold the rest into `hull -p` flags. Decide after the grep in P2-31. |
