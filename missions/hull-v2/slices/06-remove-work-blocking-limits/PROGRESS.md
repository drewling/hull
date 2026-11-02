# Slice 06 progress

## Current state

Batch 1 is partial: the implicit route-set deadline and route/fallback-count caps are removed, shell has no implicit deadline or 24-hour rejection, and file reads can continue by version-checked pages. Per-route connection timeouts are configurable with a 10-second default. Public project writes now accept content above the former 1 MiB admission ceiling while retaining staged writes and visible undo-unavailable outcomes. Chunked write/edit handling, large patch recovery, and representative acceptance remain.

Batch 2 is partial: transcript, mission, briefing, presence and startup recovery have bounded cursor/page paths. Transcript continuation rejects cursors without a last sequence so malformed resumes cannot replay from the first page. Oversized briefing events now preserve folded results and report the blocker and exact unscanned project scope without exposing an unsafe continuation cursor. This path is intentionally non-resumable until the blocking event is readable. Broader partial-scan acceptance remains open. Public full-snapshot and staged-write limits remain.

Batch 3 is partial: project listing and search continuation exist, with bounded per-call windows. Search continuation remains on its feature branch pending integrated review. Store briefing now aligns its authorized-project bound with the app and Runtime's 10,000-project scope and uses a compact scope-bound cursor; traversal beyond that caller bound remains open. Todos, background shell queue/output cursors, full roster and eligible-seat traversal remain open.

Batch 4 remains open: registered subprocess stdin honors its host-selected per-registration bound instead of a fixed 64 KiB ceiling, and its explicit timer-representable timeout no longer has a global 30-second cap. Fixed arguments remain host-authorized and reject NUL; configured output remains bounded. A focused offline test accepts a 31-second registration and rejects a timeout outside the timer range. HookRuntime admits each already serialized host-built event payload instead of imposing a separate fixed 64 KiB stdin ceiling, while retaining the configured timeout and bounded output. Source audit confirms skill discovery caps at 64 skills and 512 directories, command discovery at 384, and imports at five files, 2 MiB per file, and 1,000 candidates. Skill/command loading remains byte-bounded. Omitted discovery and import-limit outcomes are surfaced; rewrite budget overflow is an explicit Runtime error. Proposal evidence failures are retryable, but App has no load-more control. Runtime and App voice monitors enforce an unconditional 30-second capture stop with no caller-selected duration. Microphone/device acceptance has not been run.

### Verified increment

- [x] Replaced Hull's aggregate 8 KiB ceiling on registered fixed arguments with host-selected per-registration byte and argument-count budgets. Registration rejects either excess, and immutable arguments are shared across calls instead of deep-cloned per invocation. The focused process integration test launches `/usr/bin/printf` with an 8 KiB+ fixed argument inside its explicit budget and verifies the execution result. OS spawn failures remain reported as `process_start_failed`.

## Critical recovery boundary

The recovery/admission gate remains process-local to retained Store instances. `Store::open` now derives its exclusive sidecar coordinator lock from the canonical database path, including existing and dangling symlinks; subprocess regressions cover both alias forms. This closes the symlink lock-bypass case only. Hard-link WAL/SHM sidecar safety, path-replacement races, crash survivors and escaped subprocess descendants remain unproven. Do not claim complete crash-safe or restart-safe recovery, or that an owner fence alone proves workers stopped. Preserve real late receipts and uncertain send/write outcomes.

## Open gaps

All four SPEC proof boxes remain open. Finish each batch's representative acceptance and integrated review without weakening identity, cancellation, paging, replay or persistence safeguards. A package test or Runtime-only result is not slice-wide acceptance.
