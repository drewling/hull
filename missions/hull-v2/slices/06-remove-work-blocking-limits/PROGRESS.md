# Slice 06 progress

## Current state

Batch 1 is partial: the implicit route-set deadline and route/fallback-count caps are removed, shell has no implicit deadline or 24-hour rejection, and file reads can continue by version-checked pages. Per-route connection timeouts are configurable with a 10-second default, and per-hook timeouts have no fixed one-day ceiling. Public project writes now accept content above the former 1 MiB admission ceiling while retaining staged writes and visible undo-unavailable outcomes. Multi-file patch writes now persist a per-call batch journal and durable before-images before installation, with startup rollback that checks recorded before/after states and fails closed on an unrecorded state. Chunked write/edit handling, cross-process recovery guarantees, complete crash-boundary acceptance, and integrated review remain.

Batch 2 is partial: transcript, mission, briefing, presence and startup recovery have bounded cursor/page paths. Public full-snapshot and staged-write limits remain. Project-context scans and resumable partial outcomes after resource errors are not complete.

Batch 3 is partial: project listing and search continuation exist, with bounded per-call windows. Search continuation remains on its feature branch pending integrated review. Todos, background shell queue/output cursors, full roster and eligible-seat traversal remain open.

Batch 4 remains open: authored workflow/subprocess/user-model work and App microphone/device proof are not complete. Voice caller limits must be verified before claiming the hidden stop is removed.

## Critical recovery boundary

The recovery/admission coordinator is process-local to retained Store instances. Separate `Store::open` instances, process restarts, crash survivors and escaped subprocess descendants are not proven quiescent. Do not claim crash-safe or restart-safe exclusion, or that an owner fence alone proves workers stopped. Preserve real late receipts and uncertain send/write outcomes.

The current multi-file patch captures pending before-images per path, stages transient files, installs targets sequentially, then marks all snapshots installed in one Store transaction. Pending mutation snapshots are included in startup recovery views: Runtime stops before filesystem reconciliation or interrupting active runs, and Store recovery completion independently remains blocked. Undo retention skips rounds containing pending snapshots, preserving the fail-closed marker while evicting installed undo history. Live patch rollback failures retain pending snapshots when rollback or install completion is unverified. Each patch call now also persists a batch identity, target paths, expected before/after states and durable before-image backups before installation. Startup recovery validates complete batches and checks every target and backup before restoring any file. Store tests now cover reopening after simulated installation, third-state preservation, multi-file replacement plus new-file rollback after a simulated partial rollback, incomplete journals, missing backups, and concurrent batch admission. These checks improve recovery but do not prove every crash boundary or process-level exclusion: separate Store instances, competing Hull processes, crash survivors and escaped subprocess descendants are not proven quiescent. `tool_round` remains shared by every tool call in one provider turn, so it is not a per-call batch identity. Keep patch limits until complete crash-boundary acceptance and cross-process recovery guarantees are demonstrated.

## Open gaps

All four SPEC proof boxes remain open. Finish each batch's representative acceptance and integrated review without weakening identity, cancellation, paging, replay or persistence safeguards. A package test or Runtime-only result is not slice-wide acceptance.
