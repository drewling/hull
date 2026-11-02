# Slice 06 progress

## Current state

Batch 1 is partial: the implicit route-set deadline and route/fallback-count caps are removed, shell has no implicit deadline or 24-hour rejection, and file reads can continue by version-checked pages. Per-route connection timeouts are configurable with a 10-second default, and per-hook timeouts have no fixed one-day ceiling. Public project writes now accept content above the former 1 MiB admission ceiling while retaining staged writes and visible undo-unavailable outcomes. Chunked write/edit handling, large patch recovery, and representative acceptance remain.

Batch 2 is partial: transcript, mission, briefing, presence and startup recovery have bounded cursor/page paths. Public full-snapshot and staged-write limits remain. Project-context scans and resumable partial outcomes after resource errors are not complete.

Batch 3 is partial: project listing and search continuation exist, with bounded per-call windows. Search continuation remains on its feature branch pending integrated review. Todos, background shell queue/output cursors, full roster and eligible-seat traversal remain open.

Batch 4 remains open: authored workflow/subprocess/user-model work and App microphone/device proof are not complete. Voice caller limits must be verified before claiming the hidden stop is removed.

## Critical recovery boundary

The recovery/admission coordinator is process-local to retained Store instances. Separate `Store::open` instances, process restarts, crash survivors and escaped subprocess descendants are not proven quiescent. Do not claim crash-safe or restart-safe exclusion, or that an owner fence alone proves workers stopped. Preserve real late receipts and uncertain send/write outcomes.

The current multi-file patch captures pending before-images per path, stages transient files, installs targets sequentially, then marks all snapshots installed in one Store transaction. Pending mutation snapshots are now included in startup recovery views: Runtime stops before filesystem reconciliation or interrupting active runs, and Store recovery completion independently remains blocked. Undo retention now skips rounds containing pending snapshots, preserving that fail-closed marker while evicting installed undo history. A live patch rollback failure previously discarded the pending snapshots; Runtime now retains them when rollback or install completion is unverified, so startup remains blocked on the known uncertain state. These are containment improvements only. Store staged writes separately persist and fsync per-command before-image backup files, but the patch route bypasses that protocol and startup reconciles staged writes independently, so those backups do not yet provide patch-call rollback. There is still no durable patch-call identity or expected after-state before install, and a crash mid-install cannot be safely resolved from the persisted patch records. The recovery design must persist a batch identity and expected states before the first install, retain recovery before-images independently of user undo retention, serialize competing Hull processes, and only roll back when every target still matches an expected before/after hash. Any third state must remain uncertain and untouched. A further constraint is now verified: `tool_round` is shared by every tool call in one provider turn, while mutation snapshots are unique per path per round. It cannot identify an individual patch batch, and overlapping patch calls in the same turn cannot safely reuse those snapshots as per-call recovery images. Recovery needs per-call durable state that handles multiple and overlapping calls within one turn. Keep patch limits until those guarantees are implemented and restart/concurrency tests prove them.

## Open gaps

All four SPEC proof boxes remain open. Finish each batch's representative acceptance and integrated review without weakening identity, cancellation, paging, replay or persistence safeguards. A package test or Runtime-only result is not slice-wide acceptance.
