# Slice 06 progress

## Current state

Batch 1 is partial: the implicit route-set deadline and route/fallback-count caps are removed, shell has no implicit deadline or 24-hour rejection, and file reads can continue by version-checked pages. Per-route connection timeouts are configurable with a 10-second default. Large streamed edits/writes/patches and representative acceptance remain.

Batch 2 is partial: transcript, mission, briefing, presence and startup recovery have bounded cursor/page paths. Oversized briefing events now preserve folded results and report the blocker and exact unscanned project scope without exposing an unsafe continuation cursor. This path is intentionally non-resumable until the blocking event is readable. Broader partial-scan acceptance remains open. Public full-snapshot and staged-write limits remain.

Batch 3 is partial: project listing and search continuation exist, with bounded per-call windows. Search continuation remains on its feature branch pending integrated review. Todos, background shell queue/output cursors, full roster and eligible-seat traversal remain open.

Batch 4 remains open: registered subprocess stdin honors its host-selected per-registration bound instead of a fixed 64 KiB ceiling, and its explicit timer-representable timeout no longer has a global 30-second cap. Fixed arguments and bounded output remain. A focused offline test accepts a 31-second registration and rejects a timeout outside the timer range. HookRuntime admits each already serialized host-built event payload instead of imposing a separate fixed 64 KiB stdin ceiling, while retaining the configured timeout and bounded output. Source audit confirms skill discovery caps at 64 skills and 512 directories, command discovery at 384, and imports at five files, 2 MiB per file, and 1,000 candidates. Skill/command loading remains byte-bounded. Omitted discovery and import-limit outcomes are surfaced; rewrite budget overflow is an explicit Runtime error. Proposal evidence failures are retryable, but App has no load-more control. Runtime and App voice monitors enforce an unconditional 30-second capture stop with no caller-selected duration. Microphone/device acceptance has not been run.

## Critical recovery boundary

The recovery/admission coordinator is process-local to retained Store instances. Separate `Store::open` instances, process restarts, crash survivors and escaped subprocess descendants are not proven quiescent. Do not claim crash-safe or restart-safe exclusion, or that an owner fence alone proves workers stopped. Preserve real late receipts and uncertain send/write outcomes.

The current multi-file patch captures pending before-images per path, stages transient files, installs targets sequentially, then marks all snapshots installed in one Store transaction. It has no durable patch-call identity or expected after-state before install. Store startup snapshots and Runtime startup reconciliation load/reconcile pending `staged_writes`, not pending `project_mutation_snapshots`; Runtime's final startup check and the Store recovery-blocker query also omit mutation snapshots. The blocker query checks runs, attempts, effects, and staged writes, so recovery can finish and admit later work while a patch snapshot remains pending. A crash mid-install can therefore evade the existing recovery classification and cannot be safely resolved from the persisted patch records. The recovery design must persist a batch identity and expected states before the first install, retain recovery before-images independently of user undo retention, serialize competing Hull processes, and only roll back when every target still matches an expected before/after hash. Any third state must remain uncertain and untouched. Keep patch limits until those guarantees are implemented and restart/concurrency tests prove them.

## Open gaps

All four SPEC proof boxes remain open. Finish each batch's representative acceptance and integrated review without weakening identity, cancellation, paging, replay or persistence safeguards. A package test or Runtime-only result is not slice-wide acceptance.
