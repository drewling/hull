# Slice 06 progress

## Current state

Batch 1 is partial: the implicit route-set deadline and route/fallback-count caps are removed, shell has no implicit deadline or 24-hour rejection, and file reads can continue by version-checked pages. Per-route connection timeouts are configurable with a 10-second default. Large streamed edits/writes/patches and representative acceptance remain.

Batch 2 is partial: transcript, mission, briefing, presence and startup recovery have bounded cursor/page paths. Oversized briefing events now preserve folded results and report the blocker and exact unscanned project scope without exposing an unsafe continuation cursor. This path is intentionally non-resumable until the blocking event is readable. Broader partial-scan acceptance remains open. Public full-snapshot and staged-write limits remain.

Batch 3 is partial: project listing and search continuation exist, with bounded per-call windows. Search continuation remains on its feature branch pending integrated review. Todos, background shell queue/output cursors, full roster and eligible-seat traversal remain open.

Batch 4 remains open: registered subprocess stdin now honors its host-selected per-registration bound instead of a fixed 64 KiB ceiling. HookRuntime admits each already serialized host-built event payload instead of imposing a separate fixed 64 KiB stdin ceiling, while retaining the configured timeout and bounded output. Authored skill/command discovery and loading, user-model work, and App microphone/device proof remain incomplete. Voice caller limits must be verified before claiming the hidden stop is removed.

## Critical recovery boundary

The recovery/admission coordinator is process-local to retained Store instances. Separate `Store::open` instances, process restarts, crash survivors and escaped subprocess descendants are not proven quiescent. Do not claim crash-safe or restart-safe exclusion, or that an owner fence alone proves workers stopped. Preserve real late receipts and uncertain send/write outcomes.

## Open gaps

All four SPEC proof boxes remain open. Finish each batch's representative acceptance and integrated review without weakening identity, cancellation, paging, replay or persistence safeguards. A package test or Runtime-only result is not slice-wide acceptance.
