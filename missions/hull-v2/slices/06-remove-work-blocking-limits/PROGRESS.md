# Slice 06 progress

Batch 1 is in progress. This change removes the implicit 120-second route-set deadline and route-count/fallback-count ceilings, while bounding provider route configuration input to 1 MiB and retaining route validation and explicit cancellation. This does not complete Batch 1 or prove the slice. The 2026-10-26 15:43 authorization permits assigned nonoverlapping work before B11/final docs where practical. Slice numbering remains after 05. No new table, crate or approval gate. Source locations below are entry points, not stable line numbers or acceptance evidence.

## Next, in order

1. **Deadlines, routes and large edits.** Owner: Runtime/providers owner, coordinated with Store for undo.
   - Files: `crates/runtime/src/lib.rs`, `host_config.rs`, `project_apply_patch.rs`, `hooks.rs`; `crates/store/src/project_mutation.rs`; `crates/providers/src/adapters/{openai,anthropic}.rs` and shared transport configuration.
   - Build: route-set deadline and four-fallback/32-configured-route ceilings are removed by the current implementation. Still remove implicit shell deadlines, hard 24-hour rejection and 1 MiB/8 MiB work rejection. Stream/chunk input, separate edit admission from undo capture, preserve transaction and read-before-edit semantics. Useful connection/idle/hook defaults become configurable with honest diagnostics. The provider route stream read-idle timeout now defaults to 600 seconds and accepts `null` to disable only that idle timeout; the 10-second connect safeguard and explicit cancellation remain. This is Hull policy, not a provider maximum thinking-time guarantee. Preserve cancellation and opt-in headless limits.
   - Done check: SPEC batch 1. Real elapsed-time waits are not required to prove a removed 24-hour rejection; use existing clock/configuration seams and a representative long/quiet operation. No new mandatory suite.
2. **Complete or disclose history scans.** Owner: Runtime/Store owners, consumers coordinated with app owner.
   - Files: `crates/runtime/src/cli.rs`, `lib.rs`; `crates/store/src/startup_snapshot.rs`, `briefing.rs`, `away.rs` and existing event cursor DTOs.
   - Build: replace transcript 100-page, recovery 10,000-event, mission 100,000-event and briefing/presence/project-context silent cutoffs with paging/checkpoints. Return exact scanned scope/high-water, continuation and omitted scope. Preserve recovery claims, idempotence and uncertainty handling.
   - CLI transcript traversal (this assigned batch): bounded 100-message/1 MiB pages continue until the stable Store cursor is exhausted. Ctrl-C returns the accumulated scanned range, high-water and exact next cursor when a snapshot exists, with `complete`, `has_more` and `cancelled` fields. Cancellation before the first page reports an unknown `has_more` and requires a fresh scan. The existing 10,000-item startup snapshot used to locate an inactive seat's run, startup recovery, mission history and briefing/presence/project-context scans remain outstanding; this PR does not close batch 2.
   - Done check: SPEC batch 2. Exercise final and explicitly partial scans, not only a raised constant.
3. **Search, todos, background work and complete rosters.** Owner: Runtime/Store owners with core todo and app/CLI consumers.
   - Files: `crates/runtime/src/project_search.rs`, `todo.rs`, `shell.rs`, `seat_view.rs`; `crates/core/src/todo.rs`; `crates/store/src/project_work.rs`, `seat_view.rs`, `decision.rs`, `briefing.rs`, `lib.rs`.
   - Build: cursor search rather than skipped large files or silent scan/result/line cuts; persist all todos and disclose nudge remainder. Queue background tasks with backpressure, disk-backed bounded output/read cursors/gaps and per-task cancel. Page roster/eligible-seat traversal and authorized project sets. A 500-record page is not a total cap when continuation works. Protect process/output resources through very high configurable bounds.
   - Done check: SPEC batch 3, including Start's eligible-seat search beyond its first page. Preserve todo stable IDs, revision checks and one-in-progress semantics.
4. **Workflows, subprocess tools, user-model context and voice.** Owner: Runtime owner with providers/voice owners as assigned by main-lead.
   - Files: `crates/runtime/src/skills.rs`, `commands.rs`, `tools.rs`, `user_model/{import,proposals,rewrite}.rs`; `crates/voice/src/capture.rs` and existing configuration/consumers.
   - Build: remove fixed work-count/body/duration/argument ceilings; page/chunk or summarize with explicit remainder. Voice stops explicitly rather than at an unconditional 30 seconds. Resource input/output/process protection remains configurable and visible; bounded transport payloads do not become total authored-work limits.
   - Done check: SPEC batch 4. Do not weaken evidence authority, credential boundaries or cancellation to accept larger context.

## Retained bounds and acceptance gaps

[The SPEC](SPEC.md#bounds-that-stay) owns the retained-bound list. All four proof boxes remain unchecked. Refresh source references before each code batch, coordinate exact files with active owners and record parked follow-ups in V1 NOTES Open nits in the same PR. No runtime change, acceptance result or final whole-pass documentation completion is claimed here.
