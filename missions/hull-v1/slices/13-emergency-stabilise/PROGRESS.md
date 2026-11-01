# Progress: Slice 13 Emergency stabilise

Status: active. Per owner direction on 2026-11-01, items 4 and 5 remain active. Items 1 and 3 are closed from Slice 13 tracking. Former item 2 remains ordinary Slice 04 to 11 work. No slice acceptance is implied.

## Item 4: Backend size audit and trim

- Several scoped trims are complete across App, MCP, voice, provider and Runtime code. They remove duplicate adapters, state and fixtures while preserving named behavior and regression coverage.
- The largest Runtime and Store modules were ranked against GOAL requirements and protected failures. `routine_send.rs` keeps atomic receipts, replay and project-scoped page behavior; `context_compaction.rs` keeps migration, authority, revision, recovery, invalidation and cancellation-race paths. No quota-only cut is justified.
- OpenAI SIWC lifecycle and tests were reviewed. Callback bounds, state/nonce/PKCE, ID-token and scope checks, profile epochs, cross-process refresh locks, redaction, atomic persistence, refresh/revocation and local credential clearing have distinct roles and regression cases; no further safe deletion was identified.
- The broader audit of hooks, skills and unused stages/types/variants is still open. Continue only where a concrete safe deletion is supported; report each removal with its code change and evidence. The roughly 30% combined-size goal is a target, not permission to weaken safety.
- Hook tests now share the existing `hooks_acceptance.rs` fixture writer, removing repeated setup in `hooks.rs`. Web fetch retains its child-process nesting test, which checks the same conversion failure and successful process exit; the duplicate direct test is removed. Net 25 code lines removed; `cargo fmt --all -- --check`, 24 hook-filtered Runtime tests, and 20 `web_fetch` tests pass.

## Item 5: Footprint baseline

- A five-sample 1/5/20-seat run exists, but idle production CLI and active Runtime paths were measured separately. It is scoped evidence, not an accepted GOAL 13 baseline.
- Runtime can report MCP session counts by opaque session identity; the focused Runtime example exercises growth, shrink and project isolation. This does not establish the production desktop/launcher host path.
- No accepted absolute memory budget is set. The proposed 20% change remains an investigation trigger, not a pass/fail limit.
- Three canonical-artifact one-seat desktop attempts on 2026-11-01 remained alive without creating the expected proof socket or loading the seeded project. Attempts 1 and 3 showed no handles matching the seeded SQLite/config files; attempt 2 recorded the missing socket but had no separate handle sample. Attempt 3 showed the Projects loading skeleton, an empty app log and no `hull-runtime` driver thread in its preserved process sample. These were failed startups, not measurements, and count as zero acceptance samples. Artifacts remain under `~/.jcode/scratch/hull-slice13-proof-IlqgS3/desktop-matrix-20261101T0430Z/cohort-1/`; all three app PIDs are absent and the slot was released. Runtime-split is conducting bounded read-only bootstrap diagnosis. Do not launch the desktop host or run desktop proof until that diagnosis identifies a safe next step. This host-safety restriction does not block source review or independent non-host checks, which do not depend on #964.
- The isolated desktop footprint runner is implemented but has not been exercised against Hull. It verifies signed-artifact provenance, seeds fresh Runtime-backed project data in per-sample data/workspace/socket paths, uses local OpenAI-compatible and stdio MCP fixtures, and records proof snapshots, process-tree RSS/CPU/FD/SQLite handles and lifecycle events. Runtime check, strict Clippy, build, fresh Runtime-seed smoke, local provider hold/release and graceful MCP-exit cleanup passed on the earlier commit. On 2026-11-01, the focused runner Python tests, Python compilation, runner `--help`, two focused App proof tests, strict App Clippy with `footprint-proof`, formatting and whitespace checks passed. The test link emitted an `ld` compact-unwind-table size warning, but tests and Clippy passed. No additional desktop app was launched for this PR. No proof commands, host measurements, cohorts or isolation checks were run. This preparation neither resolves the startup issue nor authorizes a launch. Core-QA's scope review at `ef2c917d` found no issue with the cited evidence claims, but was not PR acceptance or host proof. Independent source review and non-host checks do not depend on #964. Host acceptance remains unclaimed. The bootstrap diagnosis is a separate launch-safety question and must identify a safe next step before any desktop launch. Coordinate only actual shared artifact or window use. #964 QA is separate and is not a prerequisite for independent #1010 host acceptance.

## Acceptance gaps

- Run idle and active states through one production desktop/launcher host and report MCP session/connection counts by pooling key.
- Complete isolation and 1-to-20-to-1 growth/shrink on that same path. Set memory budgets only from the comparable accepted baseline.
- Finish the broader safe Runtime/Store audit and record removals without reducing send, persistence or data-loss protection.

## Next

After bootstrap diagnosis identifies a safe next step, coordinate only any actual shared artifact/window use, then start with the smallest desktop-host smoke: one fixture seat idle and active in the same host, with Runtime session counts. This independent #1010 host acceptance work does not depend on #964 QA. Expand to the full matrix only after that path works. Keep the Slice 04 U7 native app/frame workload separate.
