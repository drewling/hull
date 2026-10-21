# U1 integration handoff for the native app consumer

Date: 2026-10-21. Recipient: ui.impl. Routing: main.lead. This is a documentation-only preparation brief, not authorization to start slice 04 or a replacement for the [PLAN](PLAN.md). [SPEC](SPEC.md), [GOAL](../../../../GOAL.md) and the [foundation contract](../../../../docs/architecture/foundation-interfaces.md) remain authoritative.

Reading this as a keyboard-first native team workbench, not a landing page or dashboard. Use restrained native hierarchy and the designer's evidence-backed token/state brief, not marketing gradients, new visual systems or invented operational data.

## Entry gates and current readiness

At inspected main `cf39a2f`, the app entrypoint still prints a version and store/MCP/runtime library roots have no public production facade. The provider crate has merged fallback/SSE framing from PR #23, not a complete streaming adapter or runtime. Therefore proposed `SeatViewSnapshot` and control methods in PLAN are not usable APIs yet. Do not construct shadow types, replace missing authority with UI state, or count test scaffolding as a runtime.

1. Lead accepts slice 03 using the canonical [foundation acceptance matrix](../../../../docs/qa/foundation-acceptance.md), with real integration evidence. F4 MCP has priority over app work until that gate.
2. U0 rebuilds the selected **exact GPUI 0.2.2 family on Rust 1.99.1**, verifies required stable APIs, native macOS build and resolved license audit. Shared manifests/lockfile/provenance remain core.impl-owned. A required-capability failure routes a documented pinned-family exception to lead, never a silent mix of stable/head dependencies. The original [spike](../../../../docs/research/gpui-spike.md) used Rust 1.97.1 and fixed-height rows, so it does not satisfy this gate or variable-height acceptance.
3. [ADR0007](../../../../docs/adr/0007-ui-performance-budgets.md) was accepted by lead in `cf39a2f` before new timings. Preserve that baseline, its provisional target provenance and raw misses. Startup's rough empirical p95, UI-thread work budgets, presented-frame deadlines and RSS attribution are different metrics. Accessibility/IME/VoiceOver remain pass/fail, not implied by timing results.
4. U2a's designer-owned workbench brief must supply tokens, state/reference board, minimum window size and objective visual checklist before U2b styling. This brief does not choose token values or claim that board is finished.

## Exclusive file ownership and sequence

The lead's request calls this a U1 handoff to ui.impl. **ui.impl is the U1 consumer, not its core/store/runtime implementer.** Preserve the merged PLAN assignments:

| Work | Owner and exclusive files | Consumer boundary |
|---|---|---|
| U1a core contract, then store PR | core.impl: new `crates/core/src/seat_view.rs`, core exports; `crates/store/src/**` migrations/control/projection | Agree exact shared DTOs and persisted control revision/held delivery semantics before dependent app code. Real SQLite tests. |
| U1b runtime facade | core.impl-2: new `crates/runtime/src/seat_view.rs`, `control.rs`, runtime facade exports/owned manifest | Snapshot+cursor, replay, transcript paging and guarded commands through Runtime only. |
| U0 | ui.impl: spike report and `crates/app/Cargo.toml`; architect ADRs separately; core.impl shared lock/provenance | Prove selected family/toolchain and native instrumentation before broad app changes. |
| U2b shell, then U3 palette | ui.impl: new `crates/app/src/theme.rs`, `shell.rs`, entrypoint, then `actions.rs`, `palette.rs` and shell wiring | U2b waits for U0/U2a/foundation acceptance and merged core DTOs. May consume an actually available read-only runtime facade until U1b lands, not invent one. |
| U4 live seats, then U5 transcript, U6b terminal UI | ui.impl: app files reserved by PLAN | Sequential later PRs. U6a PTY/process broker remains runtime-owned and must land before terminal input wiring. |
| U7 independent proof | core.qa public-facade tests and native acceptance report | U7a integration tests and U7b real app traces/screenshots are separate evidence. |

No app SQL access, provider/RMCP session handles, UI-owned PTY process, runtime dependency on GPUI, new crate or backend implementation in this brief. Do not edit another row's files without a lead handoff.

## Contract acknowledgement before code depends on U1

Core/runtime owners publish exact types/signatures with the candidate SHA. ui.impl and QA acknowledge IDs, cursor/gap behavior, paging anchors, stale/unavailable states, command receipts/errors and generation/control revision semantics. Names in PLAN are proposals until that join. design.architect updates the foundation document for agreed deviations and flags unreviewed drift to the independent reviewer.

- Read path: all seats in the required project, including dormant, failed and missionless. Snapshot and replay share a coherent cursor. Deduplicate committed events, resnapshot reported history/lag gaps (not numeric holes from project-filtered global cursors), invalidate late results on project/selection changes, dispose old subscriptions. Viewing never wakes execution. Unknown cost stays unknown.
- Rendering: provisional text cannot replace committed transcript/effect/usage/control state. Preserve stable block identity and scroll anchors, bound UI pages/caches without deleting durable history, and keep parsing/file reads off the UI thread. Hidden views stop fine-grained rendering, not the run.
- Control path: observed/read-only until effective guard, real quiescence and acknowledged generation-bound human-input lease. Pending, protected, controlling and blocked takeover are distinct. Stop is cancellation, not rollback or handback. Commands revalidate stable IDs and revision at admission. No raw PTY input handle or optimistic authority.
- Restart/two-window path: persisted guard precedes automatic writers, old leases fail, one control winner, explicit reacquisition/handback. Focus loss/window close/sleep never implies consent. Held input is reviewed explicitly, never auto-flushed.

## Existing Mobbin evidence to carry into the PR

These canonical URLs were inspected in the merged [shell research](../../../../docs/research/ui-shell-command-palette.md), [toolkit](../../../../docs/research/toolkit.md) and PLAN. This handoff reuses that dated evidence and does not claim a fresh live interaction test:

| Reference | Borrow / limitation |
|---|---|
| [Replit command palette](https://mobbin.com/screens/9bfad190-392c-4ad0-ba1b-6475cd1bd0d8) | Contextual query/results and shortcut hierarchy over a visible workbench. Do not copy web chrome. |
| [Replit shortcut settings](https://mobbin.com/screens/ff45e13e-7ef5-4178-9434-dd7382fcff1c) | Labeled actions and explicit keycaps. Not palette filtering/focus correctness evidence. |
| [Browserbase run detail](https://mobbin.com/screens/38e3e1bc-2a5c-4f7b-aa64-00ab6f736224) | Observation/status/detail hierarchy, not safe takeover evidence. |
| [Superhuman](https://mobbin.com/screens/85dc5994-9360-428d-9092-7425e070ed7f) and [Fey](https://mobbin.com/screens/ff52ac90-4d18-4765-98da-df1e362a5ee1) | Shortcut discovery illustrations only. No marketing gradients or performance conclusions. |

Designer U2a owns inspected roster/terminal/control references and pinned Zeron images. Missing evidence stays explicit rather than being filled by unrelated screenshots. Study Zed app architecture without copying its GPL/AGPL app code. GPUI's Apache-2.0 boundary and actual ports require provenance review.

## What done looks like at each acceptance boundary

- U1a/U1b: production store/runtime public-facade tests prove atomic snapshot/replay, guard/control races, stale lease rejection, writer-in-flight handling and restart protection. Deterministic adapters are useful, copied loop implementations are not acceptance.
- U2b/U3: launch the real native app against Runtime, prove project switch/reopen/empty/error states, Cmd-K query, arrows/Enter/Escape/focus return, IME and terminal-key isolation. Stale results cannot act on another seat. The designer checks both themes, live system appearance, contrast, truncation, minimum size, visible focus, Reduce Motion/Increase Contrast.
- U7: run PLAN's full walkthrough matrix, native screenshots for every required state and recorded typing-guard/takeover/handback proof. Include actual provider/PTY path, public-facade failure tests and ADR0007's native performance traces. GOAL13's real Runtime 1/5/20 idle/active totals stay separate from UI attribution/100-seat stress.
- Each PR includes actual candidate SHA, commands/results, artifacts, explicit missing evidence, green CI and independent review. The lead alone routes implementation and merges. No foundation, native or performance acceptance is claimed by landing this brief.

## Interface-watch continuation

At the initial query on main `cf39a2f`, F2a/F3a/F4 production APIs were not represented on the public roots checked and no open PR was returned. F4 then opened PR #27 at `323f008`; its endpoint/transport pool identity and broker-cancellation reconciliation were flagged to owner/reviewer, not silently accepted as contract changes. Owners have been asked to send readiness/merge SHA and exact signatures. On each notice, inspect the landed source/tests, compare ownership and ordering against the foundation contract, update docs in a small PR, and send any authority/replay/cancellation drift to reviewer and lead. This is event-driven follow-up, not a claim those future interfaces have passed. Do not keep polling or move their implementation into app code.
