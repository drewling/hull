# Slice 03 implementation plan

<!-- mission-status:start -->
## Generated plan delivery status

Done means all listed delivery PRs merged. It is not proof-contract acceptance. Unmapped items remain open.

| Plan item | State | Delivery PRs |
|---|---|---|
| F1 | done | #21, #57 |
| F2a | done | #31 |
| F2b | done | #53, #63 |
| F3a | done | #23, #30, #32, #35, #42, #134, #164 |
| F3b | done | #160, #161, #171, #174, #184, #189, #190 |
| F3c | done | #117, #128, #142, #147, #148, #150, #151, #153, #154, #156, #158, #166, #176, #179, #183, #187, #223, #227, #234 |
| F4 | done | #27, #40, #43 |
| F5a1 | done | #66 |
| F5a2 | done | #79, #86 |
| F5a3 | done | #89 |
| F5b | done | #93, #96, #105 |
| F5c | done | #116, #119, #122, #133 |
| F6 | done | #109, #112, #114, #115 |
| F7 | done | #120, #135, #137, #139, #140, #141, #143, #144, #146, #152, #155, #157, #159, #162, #172, #178, #182, #186, #191, #219, #225, #233, #235, #237, #241, #249, #263, #274, #278, #285, #287, #305, #306, #317, #322, #323 |
| F8 | done | #145 |
| T1a | done | #301 |
<!-- mission-status:end -->

Design owner: design.architect. Implementation routing owner: main.lead. Date: 2026-10-21. [SPEC](SPEC.md) is acceptance authority. [Foundation interfaces](../../../../docs/architecture/foundation-interfaces.md) defines proposed shared contracts. Root workspace PR #12 is merged with the six approved crate directories. This plan does not declare foundation complete or authorize the next phase.

## Integration rules

- core.impl owns shared `Cargo.toml`, `Cargo.lock` and `docs/PROVENANCE.md` edits, serializing dependency additions from the other PR authors. Each author owns their crate manifest, sends exact root dependency/lock and source-attribution requirements to core.impl, and does not resolve a shared file by discarding another author's changes. Lockfile updates are integrated before dependent CI evidence. No per-task additional crates.
- Source additions stay in assigned directories below. Tests inside an implementer's `src/` remain theirs. core.qa owns `crates/runtime/tests/`, `docs/qa/foundation-acceptance.md` and `docs/qa/footprint-baseline.md`; runtime owner coordinates dev-dependency/feature declarations in `crates/runtime/Cargo.toml`. MCP/provider/store contract tests live under their owning crates, not QA's runtime integration files.
- Public shared types live in core. In wave 1, consumers acknowledge names, error classes and the common `tokio_util::sync::CancellationToken` import (runtime-owned run token, attempt/effect child tokens, no core dependency) before using them. Async helper aliases belong in the consuming adapter boundary or a minimal shared location agreed by its consumers, not a new crate. No core dependency on store, runtime or RMCP.
- Work starts from merged current main, branch per PR. Independent reviewer reads each PR and its real checks before lead merges. A dependency change after a dependent PR branches requires a rebase and fresh checks.
- Every port PR supplies exact pinned source path/SHA, resulting Hull path, retained copyright/licence and adaptation description. core.impl adds those entries during serial integration, before the port PR is accepted. Study-only sources are labeled study-only. Do not copy Zed app code or the unlicensed bundle.

## Dependency waves and PR-sized tasks

| ID / wave | Owner and exclusive files | Deliverable and dependency | Required evidence before merge |
|---|---|---|---|
| F1 / 1 | core.impl: `crates/core/**`, shared root files above | IDs/scope validation, normalized messages/tools, event envelopes, run/effect/fence/usage value types. Depends on merged scaffold and this design. Freeze enough types for F2/F3/F4 to proceed in parallel. | Serialization round trips including exact non-UUID provider call references, foreign-parent/slice-without-mission rejection, project-only task, distinct internal IDs/call correlation; all consumers acknowledge the core seam. |
| F2a / 2 | core.impl: `crates/store/**` | Migrations, linked SQLite version gate, local coordinator lock, typed commands and dedup receipts, transactional event cursor/snapshot, owner fences and wake intents. Depends F1. | Real temporary SQLite tests: same-ID replay, payload conflict, stale fence, atomic failed handoff, coherent snapshot+cursor, two-coordinator rejection, concurrent write/checkpoint. Actual linked SQLite version recorded. |
| F8 / 2 | core.impl: `crates/core/src/events.rs`, `crates/store/**`, `crates/runtime/src/lib.rs`, roster acceptance tests | Minimal durable project/seat roster: idempotent create commands, records, typed events, additive migration and bounded Runtime read. Depends F1/F2a; remains separate from task/run snapshots. No pods, missions, UI, occupants or launch behavior. | Public Store and Runtime acceptance on real SQLite: create project/seat, coherent bounded roster/cursor, event role payload, same-command replay after reopen, changed-payload conflict, atomic validation failures, v9 migration preserving unknown project creation time; strict per-package tests/clippy on both pinned and MSRV toolchains. |
| F3a / 2 | core.impl-2: `crates/providers/**` | Object-safe immutable provider boundary, typed stream/errors, approved-route fallback, Retry-After/budget handling, per-attempt usage/pricing and first production wire adapters. Depends F1, not store. | Scripted wire responses and truncated stream/tool fragments; original native call reference retained across serialization, parallel calls/results correlated without list-order assumptions, orphan/missing-reference rejection; auth quarantine, 429/5xx/deadline/cancel and price/usage dedup tests. Existing-auth live adapter smoke separately identified, never substituted with a fixture. |
| F4 / 2 | ui.impl: `crates/mcp/**` | RMCP stdio+Streamable HTTP lifecycle, project/root/auth-keyed sessions, tool discovery and invocation, scoped callback brokerage, cancellation/reconnect cleanup. Depends F1, not runtime. | Real local MCP server processes over both transports, negotiated initialization, paginated tools/schema change, cross-project isolation, timeout/uncertain call, child cleanup. Record RMCP version/features/MSRV and redacted transcript. |
| F2b / 3 | core.impl: `crates/store/**` | Authored context/checkpoint pins, staged-write reconciliation, run/attempt/effect recovery queries, dormancy/wake acquisition transactions. Depends F2a and agreed runtime recovery contract. | Actual files+database: crash windows before/after install, conflicting human edit, corrupt/truncated staging, old checkpoint cannot regress a settled effect, wake dedup/new generation. |
| F3b / 3 | core.impl-2: `crates/providers/**` | Remaining baseline provider coverage and adapter/auth matrix, capability gates and catalog routing. Depends F3a. Can merge in several small provider-family PRs, before or after F5a1 or F5a2 as lead prioritizes. | Inventory each jcode baseline provider kind with Hull support path, auth mode and protocol tests. Unsupported entries remain visible blockers or explicit reviewed scope decisions, not silently counted as covered. |
| F5a1 / 3 | core.impl-2: `crates/runtime/src/**`, `crates/runtime/Cargo.toml`, `crates/runtime/examples/**` | Public headless facade and provider-only streamed generation with durable run/attempt/usage and cancellation. Depends F2a/F3a. No executable tool path is exposed in this first PR. | Public-facade project/seat/task creation, provisional vs durable output, generation cancellation and persisted usage through a scripted adapter. This partial PR does not satisfy the harness tool requirement. |
| F5a2 / 3 | core.impl-2: same runtime files, sequential after F5a1 | Sole tool broker, minimal project-file/process tools and durable effect protocol. Depends F5a1/F2b. | Complete tool proposals only, persisted intent-before-effect, fence/cancel-gated dispatch, result-before-next-generation, reopened-store reconstruction of original provider call/result correlation with adapter caches discarded, no replay of settled tools, late receipt/uncertain outcome tests. |
| F5a3 / 3 | core.impl-2: same runtime files, sequential after F5a2 | Wire production MCP adapter to mandatory runtime broker and headless tool roundtrip. Depends F5a2/F4. Example calls production facade, no separate loop. | Both MCP transport paths through the facade, unauthorized call produces zero server invocations, scoped callback checks, real tool result feeds the next generation, disconnect uncertainty and cancellation. |
| F5b / 4 | core.impl-2: same runtime files | Startup reconciliation, configurable seat/rig idle, explicit wake/backoff, coordinator shutdown and sleep/resume fence checks. Depends F2b/F5a3. | Injected-clock idle state table plus actual subprocess restart, pending/unknown effects not idle, human lease gate, simultaneous wake one occupant, explicit Quit terminates owned work. |
| F3c / follow-up | core.impl-2: `crates/providers/**`, live provider example | Jcode OAuth credential sources and authenticated Anthropic/Codex provider path. Delivery PRs #117 and #128. Credentials remain local and redacted. | Existing-auth live public Runtime tool roundtrip; distinct tool names remain distinct on the wire, endpoint binding retained, no credential material in evidence. |
| F5c / follow-up | core.impl: `crates/core/**`, `crates/store/**`, `crates/runtime/src/**`; QA: runtime integration tests | Interrupted-turn recovery after abrupt termination, durable transcript retention, explicit new-attempt retry without blind redispatch. Delivery PRs #116, #119 and #122. | Real SQLite migration/reopen and killed-child public Runtime acceptance; unsettled effects remain recovery-required, retry has its own receipt and fresh owner fence, previous transcripts and usage remain retained. |
| F6 / 4 | core.qa: `crates/runtime/tests/**`, `docs/qa/foundation-acceptance.md`, `docs/qa/footprint-baseline.md` | Public-facade integration tests and manual/credentialed proof script. Draft matrix during wave 1, API-dependent code after F1 contract acknowledgment. Depends F5a3/F5b and complete coverage matrix for final verdict. | All proof rows below observed on merged candidate. Fault fixtures remain separately labeled from live evidence. No copied loop or synthetic harness as final acceptance. |
| F7 / maintenance | design.architect: `docs/scripts/mission-status*`, CI/template and mission status projections | Reproducible proof and plan status from rig readiness and merged PR metadata, with committed offline snapshot and idempotent generated blocks. | Fresh-clone offline drift check; actual refresh ticks only accepted items, preserves narrative, rejects missing post-rule plan IDs, and stays byte-idempotent. |
| T1a / maintenance | core-impl: root `Cargo.toml`, `Cargo.lock`, dependency inventory and migration records | Refresh eligible non-app direct dependency pins to current stable releases after F7; preserve the app toolkit boundary for T2 and avoid source/API-breaking major upgrades. Depends on F7 and the accepted toolkit migration plan. | Inventory every direct dependency and target-specific/dev dependency; record version/MSRV/source evidence; locked Rust 1.99.1 workspace check, fmt, strict all-target Clippy, all-target tests and doctests; preserve existing public Store/provider/MCP/Runtime tests. |

F5a1/F5a2/F5a3 replace the former F5a row, are three sequential reviewable PRs with unchanged ownership, and do not defer any final proof. Runtime owner confirmed this split on 2026-10-21. F3b and that runtime sequence share an owner, so the lead orders them rather than pretending they run concurrently. F2a/F3a/F4 are the main parallel wave. F2b can overlap F5a1 after its recovery method contract is fixed, but merges before F5a2's durable tools. Need a changed shared type? Ask core.impl for its small core PR instead of editing the same file from two seats.

## Delivery PR mapping

This authored mapping records delivery, not satisfaction of every acceptance check. `mission-status` derives done/open below from merged PRs. F3b remains open: the remaining baseline provider inventory is not delivered by the two implemented provider families. Historical scope and manual OS gaps remain in the acceptance report. New scope must add its plan row in the same PR.

| Plan item | Delivery PRs |
|---|---|
| F1 | #21, #57 |
| F2a | #31 |
| F2b | #53, #63 |
| F3a | #23, #30, #32, #35, #42 |
| F3b | none recorded |
| F3c | #117, #128 |
| F4 | #27, #40, #43 |
| F5a1 | #66 |
| F5a2 | #79, #86 |
| F5a3 | #89 |
| F5b | #93, #96, #105 |
| F5c | #116, #119, #122 |
| F6 | #109, #112, #114, #115 |
| F7 | none recorded |
| T1a | none recorded |

## Acceptance matrix, including failure paths

Use the commands in [test plan](../../../../docs/qa/test-plan.md): format, workspace all-target Clippy with denied warnings, workspace all-target tests and doctests. Real Cargo checks now run, not the earlier manifest-absent CI no-op. Attach commit SHA, OS, command, exit status and redacted observed output to evidence. This document has no runtime test result yet.

| SPEC requirement | Public-path observation and owner | Adversarial checks |
|---|---|---|
| 1. Harness | QA creates project+rig+seat+ad-hoc task through Runtime, sees streamed response, one authorized tool result, next generation and durable final event. | Partial tool JSON, non-UUID native call IDs, multiple calls with out-of-order completion, repeated external IDs in different attempts/seats, restart between result commit and next generation with no second tool invocation, orphan-result rejection, tool error, cancelled stream, bounded output/backpressure, stale owner completion and process descendant termination. |
| 2. Providers, selection, fallback, costs | QA uses existing authorized included/local credentials for a real provider tool-call flow and approved fallback route. Inject first-route failure at adapter boundary, observe actual second-route completion and persisted separate attempts/usage. Inspect per-seat and optional mission totals, including project-only work. | Auth vs 429/5xx, Retry-After bounds, unavailable price, cancelled billed attempt, repeated usage report and no reexecution of completed tools. Live vendor availability is not forced by sending invalid bills or manipulating owner accounts. |
| 3. MCP | ui.impl launches a real minimal MCP server via stdio and a real HTTP listener via Streamable HTTP, discovers and invokes through the production MCP adapter. QA exercises one such tool through Runtime. External server smoke if available is additional evidence, not necessary to make a local real server into a mock. | Init negotiation, pagination, schema change, project/root/auth isolation, unsolicited callback rejection, unauthorized call through Runtime yields zero server invocations, mid-effect disconnect, no reconnect replay, transport close cleans children. |
| 4. Files/restart | QA starts production headless facade in a child using a temporary project, waits on a committed marker, sends kill -9, relaunches same project. Observe same task/context resumed with a new fence, settled effect not repeated. | Separate kills before intent, after intent/before dispatch, after external effect/before receipt and after receipt. Ambiguous execution must remain uncertain or reconcile, never appear exactly-once by assertion. Test truncated stage, edit conflict, second coordinator, migration failure, DB/file error diagnostics. |
| 5. Idle/wake | QA shows configured seat and rig become dormant, release execution resources and wake on new work into retained state, without cloning the task. | Disabled timeout, active provider/tool, queued obligations, unknown state, human control, double wake, stale timers and startup backoff. Injected-clock tests plus a documented actual macOS sleep/wake smoke. No claim of work while fully quit or asleep. |
| GOAL 13. Team footprint | QA samples the production Runtime facade at 1, 5 and 20 seats in idle and active states with a deterministic fake provider. Record total and amortized per-seat RSS, process count, open MCP connections and file descriptors in `docs/qa/footprint-baseline.md`. | Shared Tokio/coordinator, no default per-seat process, matching-key MCP session reuse, cross-project/root/auth isolation, idle release, reconnect churn and repeat grow/shrink cycle. Fixture controls load only, not a copied runtime implementation. |

### Footprint baseline protocol (F6, GOAL 13)

The new thirteenth GOAL requirement applies throughout the build. Use one coordinator and shared Tokio runtime, lazy seat execution state and ADR 0002 dormancy. MCP reuse follows ADR 0005's endpoint/transport, project/root, credential revision and capability/authorization key. Different scopes must stay isolated even if doing so costs more resources. A seat identity alone does not require an OS process. Actual tool/MCP child processes are owned and counted separately, not hidden from the report.

QA owns the F6 measurement test/script under `crates/runtime/tests/` or an explicitly assigned dev-tool path, with runtime owner coordinating any manifest/dev-dependency changes. While F5 does not exist, design the script but do not populate a baseline with scaffold or invented numbers. Once F5a3/F5b is integrated, exercise real public project/seat creation, run/cancel, event and dormancy paths with a deterministic fake provider, real SQLite and a controlled real local MCP server. No paid calls. Record instrumentation commands, platform/toolchain/build SHA, provider workload, transcript bytes per seat, endpoint/transport and pooling-key configuration without credentials.

Run all six cells: 1/5/20 seats, idle/active. Include a zero-seat coordinator reference. Hold per-seat history/output size and active concurrency definition constant. Idle means durable dormant state after the configured timeout, not merely a quiet live run. Active means every configured seat has an acknowledged in-progress provider stream at the sampling barrier, with identical bounded rate/output duration. Warm connections consistently. After a documented settle interval, collect at least five time-stamped samples per cell and report raw values, median and range. Run one grow-to-20/shrink-to-1 cycle and check cleanup/reuse without losing durable state.

Report coordinator RSS and child-process RSS separately and the observed process-tree sum, process IDs/count, open MCP sessions/connections by pooling key, and open file descriptors per process and summed total. A stdio session has a child/pipes rather than a network socket; do not misreport it as zero MCP connections. RSS sums can double-count shared pages, so disclose the measurement method. For shared-process seats, report total/N and incremental RSS relative to the zero-seat reference as amortized values, not fictitious directly attributable seat-process RSS. Report sample errors/permission limits as unavailable, never zero. Compare identical-key sessions across N to demonstrate reuse, and distinct project/root/auth keys to prove isolation is not traded for a lower count.

**Regression proposal for lead/QA review:** on a comparable host/build/workload, flag median RSS or file-descriptor growth exceeding 20% versus the accepted same-cell baseline for investigation and repeat measurement. This is a provisional relative review trigger, not an established product cap or a measured noise bound. Any added default per-seat process or same-key MCP session multiplication is a structural regression regardless of percentage. Required independent scopes and live tool children are itemized exceptions to compare under the same workload, not permission to suppress counts. Lead/QA accepts or adjusts the trigger using the initial variability evidence before later slices use it. Keep baseline revisions and change rationale; do not replace numbers to hide regressions. Later UI/scheduling/voice slices repeat comparable cells and separate explicitly justified new subsystem cost.

A real provider call must use an existing authorized non-spending route under the rig's standing limits. Do not buy credits or silently incur new charges to produce proof. If no permitted real route is available, record the exact unavailable route/capability and keep the live-provider proof row blocked while local tests continue. Fixtures alone do not close it. Route any scope or authorization ambiguity to main.lead, not the owner directly.

## Gate to slice 04

Lead verifies every SPEC checkbox against independent review and merged candidate evidence, including provider breadth, real provider/tool/fallback/cost, both MCP transports, crash/restart, seat/rig idle/wake and the six-cell GOAL 13 footprint baseline. QA's acceptance report separates deterministic, real local-server, credentialed and manual macOS results and lists remaining limitations. Update slice PROGRESS and DECISIONS through their owners and add proof via `rig proof add`, not hand-authored proof records. An open runtime result cannot be hidden by declaring this design PR done.

Open choices to settle during foundation: SQLite Rust crate/bundling and verified linked version, exact cancellation/stream dependency versions/features, RMCP features/MSRV, real-route test availability and provider parity inventory. Awake-only behavior and the absence of a LaunchAgent stay the accepted ADR 0002 limitation. None requires an extra framework or a premature later-phase scaffold.
