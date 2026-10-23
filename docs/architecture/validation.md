---
title: Architecture validation and prerequisite joins
created_at: 2026-10-21
kind: architecture_draft
---

# Validation and prerequisite joins

This is a planned verification map, not test results. No Cargo workspace or native Hull app was built by this documentation task. Proposed test paths below identify future ownership, not existing files. Use public runtime entry points and real persistence/transport adapters for acceptance, not copied implementation or mock-only proof.

## Slice 02 acceptance

| Slice requirement | Contract | Required evidence before acceptance |
| --- | --- | --- |
| 1. Crates and direction | [README](README.md), ADR 0001 | Separately assigned implementer creates minimal empty workspace. `cargo metadata` demonstrates acyclic internal dependencies and no app-to-store bypass. Explain any crate collapse. |
| 2. Domain | [domain](domain.md) | Independent review of every relation against GOAL 1 to 13, including project-only work, valid ancestry, durable seat identity and single active obligation. |
| 3. Persistence/resume | [durability](durability-and-events.md), ADRs 0002/0003 | Review explicit file/SQL authority, generation fencing, uncertainty, close/Quit/sleep limit and recovery probes. Runtime probes are slice 03 evidence, not empty-crate proof. |
| 4. Shared events | Durability event contract | Review coherent snapshot/cursor, accepted mutation/event atomicity, bounded preview versus durable facts and schema evolution. |
| 5. Future seams | Extension contract below | Review plugin and remote boundaries as documentation only, with no host, transport or service scaffold. |
| 6. Workspace/CI | Implementer-owned Cargo and macOS workflow | Real `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` and green macOS PR CI. Documentation checks cannot substitute. |

ADRs stay proposed until independent review and lead acceptance. Slice 02 stays incomplete until workspace/CI and reviewed ADRs merge. Later feature verification is intentionally not claimed by architecture acceptance.

## GOAL traceability and future concrete checks

GOAL now has 13 requirements following PR #17 on 2026-10-21. Earlier slice 02 acceptance reports and proof entries describing a 12-item map are historical evidence, not coverage of the newly added footprint constraint. The current map below includes requirement 13; its runtime measurements remain slice 03 work.

| GOAL requirement | Architecture and phase | Proposed checks |
| --- | --- | --- |
| 1. Coherent Rust app/harness | Six boundaries, ADRs 0001/0006, slices 02/03 | Workspace dependency graph, one supervisor, Rust-owned product code and provenance/license review for each port/native engine. Reject duplicate harness ownership. |
| 2. MCP | ADR 0005, slice 03 | `crates/mcp/tests/negotiation.rs`: real stdio and Streamable HTTP fixtures, discovery/initialize fallback, unsupported version, disconnect and cancellation. `isolation.rs`: project/root/credential/capability cache/session separation. Verify no unsupported legacy SSE promise. |
| 3. Providers/fallback/cost | ADR 0003, slice 03 | `crates/providers/tests/conformance.rs`: capability/error/usage fixtures and provider catalog comparison against committed jcode catalog. `crates/runtime/tests/provider_fallback.rs`: bounded 429/outage retry, approved routes, cancellation, no duplicate effect, unknown usage distinct from zero, idempotent attempt accounting aggregated per mission/seat. Live tests use existing approved auth, no new spend. |
| 4. Zed/Zeron-quality UI | ADR 0004, slice 04 | Actual macOS keyboard, focus restore, stale-result identity, IME composition, VoiceOver and long-list tests. Capture Hull screenshots at empty/loading/error/narrow/normal states and compare against cited toolkit/shell Mobbin references and Zed/Zeron. Measure startup, memory and streaming responsiveness rather than invent targets here. |
| 5. Seats and takeover | Domain control epochs, slices 03/04 | `crates/runtime/tests/control_ownership.rs`: race automatic delivery, guard activation, two windows, human input, wake and replacement. Full control only after effective guard and execution quiescence. Return/restart never auto-replays held messages. Selecting a dormant seat causes zero wake/mutation. Native terminal keys stay terminal-owned. |
| 6. Optional missions | Domain, slices 03/05 | `crates/core/tests/scope_invariants.rs`: project-only, mission-only and slice-bound work succeed. Missing slice parent and cross-project references reject atomically. Handoff keeps task identity and exactly one active obligation. |
| 7. Routines | Durability lifecycle, slice 05 | `crates/runtime/tests/scheduling.rs`: unique `(routine_id, scheduled_for)`, occurrence/task/create-next-due transaction, duplicate wake, crash, DST, missed-run/overlap policy and catch-up. Real window-close/Quit/sleep/resume check. **Approved known gap:** no execution after Quit or while asleep/off, no LaunchAgent. Due work runs or surfaces in briefing next launch. |
| 8. Understanding user | Domain revision/provenance, slice 06 | `crates/runtime/tests/user_model.rs`: bounded rewrite/CAS, warm-import deduplication and scope, correction/counterevidence, forgetting/rebuild, untrusted-import non-authority. Held-out decisions plus novel trade-off cases evaluate predictions against actual behavior. No self-reported confidence threshold grants power. |
| 9. Single inbox | Domain decisions/events, slice 05 then 06 | `crates/runtime/tests/decisions.rs`: advisor route preserved across projects, manual response without model, duplicate clicks/retry/two windows, request revision change, dormant/human-controlled target, correction as new revision. Answer saved, delivered and work accepted are separate states. |
| 10. Away/briefing | Domain policy snapshots/events, slice 07 | `crates/runtime/tests/away.rs`: explicit switch, policy revision, hard-limit actions blocked independent of learned belief, automatic answer uses same resolution path, return briefing agrees with durable event range and pending work. No speculative expiry/cap imposed by architecture. |
| 11. Restart/idle | ADR 0002, slice 03 and native checks slice 04 | `crates/store/tests/recovery.rs` and runtime `restart_effects.rs`: kill at commit/artifact/effect boundaries, stale owner, migration, disk-full, corrupt artifact, durable cursor, live linked SQLite version and concurrent checkpoint regression. Resume pins file revisions and cannot regress SQL state. Idle excludes active tool/provider wait and human control. |
| 12. Voice | ADR 0006, slice 08 | Actual mic permissions, capture stop/cancel, transcription/edit-review/insert through trusted input broker, no guarded-target bypass, offline failure, engine latency/memory/accuracy on target device, model license and fallback disclosure. No inference engine chosen or scaffolded in architecture. |
| 13. Stays light as the team grows | [ADR 0005 pooling](../adr/0005-mcp-client-boundary.md), [ADR 0002 dormancy](../adr/0002-file-first-durability.md), [foundation runtime/measurement plan](../../missions/hull-v1/slices/03-foundation/PLAN.md), slices 03 onward | One shared Tokio runtime/coordinator, no per-seat OS process by default; create child processes only for actual tools or required transports, not idle seat identities. Pool MCP sessions only within matching endpoint/transport, project/root, credential revision and authorization/capability context. Preserve isolation while reusing connections. QA measures total and amortized per-seat RSS, process count, open MCP connections and file descriptors at 1, 5 and 20 seats, idle and active through the production facade with a fake provider. Record reproducible raw samples and baseline in `docs/qa/footprint-baseline.md`; compare later slices against it under the same workload and review the threshold proposal in the foundation plan. No footprint result exists yet. |

## Failure and integration probes

Foundation must inject process death before/after each acknowledged transaction, external dispatch and receipt. After dispatch-before-receipt, success is a reconciled receipt or explicit uncertain state, never blind retry or an exactly-once claim. Test an acknowledged command survives restart and a duplicate command returns its original receipt. Test owner expiry/replacement rejects stale completion and dispatch. In-flight external effects may continue despite cancellation and must remain visible.

Exercise file-write staging before install, after install before SQL reference, and after reference. Preserve later user edits and never accept free-text completion. Test store initialization/version mismatch/migration failure and disk-full without false acknowledgement. Compare event replay with a coherent snapshot while writes arrive. Slow UI subscribers must not block engine progress or silently lose durable facts.

Tests listed here are acceptance intentions. Local synthetic fixtures can explore failure points, but final proof must identify the actual adapter/public workflow exercised and any native-platform limitation. Empty crates prove only workspace integration.

## Future extension seams, not infrastructure

- Plugins: runtime-owned tool descriptors and effect dispatch, normalized provider capabilities and app action registration can later be adapted. No dynamic loading, Wasm host, stable external ABI or plugin permission UI is promised in v1. New adapters cannot bypass authorization or own operational state.
- Remote: command IDs, request revisions, project scope, answer receipts and cursor-based events already identify remote delivery needs. A future authenticated transport can present the same inbox and commands. Notification is a hint containing an ID, never proof of delivery/approval or a second source of truth. No mobile server, push setup or remote credentials are built now.

## Research join ledger

Checked 2026-10-21. A source revision or published version confirms inspected text, not compilation or runtime compatibility.

| Input | Inspected state | Remaining acceptance action |
| --- | --- | --- |
| Toolkit | `docs/architecture/toolkit-migration.md`, PR #1 `bccd089`, now in local main | GPUI remains conditional. Choose one coherent published/git API family and run native spike. Do not mix Zeron zui, upstream stable and gpui-pre components. |
| Shell, takeover, inbox | PR #2, merged `05444ab`; all three docs read | Incorporated effective guard before writable control, quiescence, no held replay, revisioned answers and distinct receipt/delivery states. Reviewer checks join against runtime contracts. |
| Harness, optional work, user model | Final PR #5 merged `e014de3`, all three docs read | Join complete: files own authored intent, SQLite operational history. Source hashes pinned at run start. No checkpoint can regress lifecycle/effect/acceptance. Independent domain review remains. |
| Providers, MCP, routines, away, persistence, voice | Final PR #3 merged `eb1e7af`, all six docs read | Join complete: independent primary checks confirmed the RMCP 3.6.0 planning baseline/modern protocol vs removed old SSE and SQLite WAL fixes. T1a later updated RMCP to 3.7.0 and passed locked Rust 1.99.1 workspace check, strict Clippy, tests and docs; this is compile and existing-suite evidence, not a claim of external-server or live-provider acceptance. App-wide away presence with scoped authority, no invented mandatory expiry. |
| Source provenance | Final PR #4 merged `21712ab`, `sources.md` read | Join complete: local study SHAs are not port baselines. Use committed owner forks jcode `9aad73a` and OpenRig/openjig `e69be7b`, re-read exact paths before port. Omnigel bundle stays concept-only. No code copied by these docs. |

### Dependency decisions still requiring implementation evidence

- GPUI: the selected T2 pair is gpui-pre 0.3.9 with gpui-kit 0.8.0, based on published identity and requirement evidence. The existing app remains on GPUI 0.2.2 until the atomic T2 conversion. T2 must prove graph/API compatibility and native behavior; no native performance/accessibility claim is accepted yet.
- RMCP: 3.7.0 was selected from the 2026-10-23 crates.io inventory and passed the T1a locked Rust 1.99.1 workspace check, strict Clippy, tests and docs. That establishes build and existing-suite compatibility only. External-server/live-provider behavior and any APIs not exercised by those suites still require their own acceptance; do not copy README behavior onto a different release blindly.
- SQLite: select Rust adapter after dependency review. Verify actual linked SQLite at least 3.51.3 by default, not just adapter semver. Document any deliberate fixed backport exception with evidence.
- Native engines: Rust orchestration plus thin FFI is the lead-approved interim interpretation, not a voice engine choice. Every runtime/model asset retains separate licensing and packaging review.

Research document joins are complete. The lead owns acceptance, core.impl owns the separately assigned workspace, and core.qa owns macOS CI. Dependency compatibility, independent review and real feature/native checks remain explicit open work, not permission to call the entire slice complete.
