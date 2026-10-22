# Slice 04 U7a acceptance plan: seat control and projection

Status: **plan only, not test evidence**. No U7a acceptance tests have been added or run from this document. U7a is the headless public-Runtime proof owned by core.qa. Native-app walkthroughs, screenshots, accessibility, and visual review are U7b evidence and remain separate.

Plan basis: Slice 04 `SPEC.md`, `PLAN.md`, and `U1-HANDOFF.md`, checked against `origin/main` `3d8886ca581659ec79462bfcded1d5c05af4dfbb` on 2026-10-22. U1a (#181) and U1b (#185) are marked done in PLAN. U6a remains open. The handoff predates those merges, so its “no public Runtime facade” statement is superseded by the exact current-main APIs listed below. No U7a result is inferred from source inspection.

## Goal and acceptance boundary

Prove, through the production `Runtime` public facade and real temporary SQLite, that a project seat projection is complete and cursor-coherent, observation is read-only, and human control is not represented as effective until persisted delivery protection and execution quiescence are actually observed. Prove that control leases are revision/generation-bound, stale owners cannot type, handback is explicit, and held deliveries are never silently flushed. Each assertion is gated on the required production API being present and acknowledged on the candidate SHA.

U7a does not prove native focus, IME, VoiceOver, screenshots, GPUI rendering, actual desktop windows, UI frame time, or the full PTY presentation/input experience. Those belong to U7b and the native app walkthrough. U7a must not use private Runtime methods, direct SQL, copied dispatch logic, or test-only authority bypasses as acceptance paths.

## Current public contract and blocked seams

At plan-basis `3d8886c`, the public Runtime exposes:

- `seat_view_snapshot(project, limit)`, returning a `SeatViewSnapshot` with project, event cursor, observed-at timestamp, completeness availability, and seats from one SQLite snapshot.
- `events_after(project, cursor)`, returning a bounded `EventPage` with `events` and `next_cursor`. This is durable replay, not a live subscription API. Do not infer a history-gap/lag signal or assume numeric cursor holes indicate missing events.
- `subscribe_provisional()`, returning a bounded broadcast receiver for provisional generation output. This may omit lagged provisional text and does not replace durable `events_after` or provide a live subscription to committed domain events.
- `held_delivery_page(project, seat, after, limit)`, `set_seat_delivery_policy(command_id, project, seat, expected_generation, expected_control_revision, policy)`, `record_held_delivery(command_id, input)`, and `retire_held_delivery(input)`.
- `human_control_lease(project, seat, now)` and `set_human_control_lease(command_id, project, seat, expected_revision, lease)`.

The `SeatViewSnapshot` DTO reports lifecycle, generation, task/run, route label, last activity, usage, and delivery-control dimensions. Delivery policy, control revision, and held count carry availability states. Effective guard, execution, and quiescence can be `Unknown` or `Unsupported` when Runtime lacks direct observation. Tests must preserve those states, not promote desired policy or a stored lease into proof of effective protection.

The current mainline source search found no public Runtime transcript-page, terminal metadata/output, terminal-input gateway, project-scoped live subscription for committed domain events, or child-PTY control API. `subscribe_provisional()` is limited to bounded provisional generation output, which may omit lagged text. U6a is still open in the Slice 04 plan. Matrix rows depending on the missing seams are **blocked until the Runtime owner publishes the API and an exact candidate SHA**. Do not add private substitutes or claim those rows passed.

## Provider and fixture policy

- **Working provider for an explicitly authorized optional happy-path walkthrough: OpenAI**, through Hull's own SIWC flow and provider adapter, using the authorized account's selected model. The live proof is not part of ordinary CI and does not prove seat-control safety. Confirm the exact merged candidate, explicit consent, stable signed binary procedure, pricing support, and evidence-preservation behavior before any run. Never reuse credentials or client identity from Jcode, OpenRig, Codex, or Claude tooling.
- Use deterministic scripted providers, barriers, and injected time for repeatable races, blocked writers, cancellation, stale lease, and error-path checks. These tests still exercise public Runtime commands and reads against real SQLite. Fixture-provider results are not live-provider evidence.
- No provider call is made by ordinary CI. An optional live run requires explicit operator consent, Hull-owned auth, a short bounded request, redacted output, and a recorded outcome. Never print tokens, authorization URLs, headers, private prompts, or credential material. Record cost as unavailable unless a persisted usage row has non-`None` cost and a catalog revision; do not estimate it from a separate response and present it as a stored charge.
- Tests that reopen the same database shut Runtime down with the accepted drain mode before dropping and reopening it. Store permits one active coordinator per database. Concurrency tests use independent logical clients over the supported Runtime/Store coordinator, not simultaneous independent `Store::open` connections.

## Contract freeze before implementation

Before a test depends on a name or payload, record the implementation candidate SHA and acknowledge exact public signatures and semantics for any required seam not listed above:

1. Any newly merged transcript paging, terminal metadata/output, PTY input, or child-process checkpoint API.
2. Whether durable event replay is sufficient for the row or a subscription/lag API has been merged.
3. The Runtime observation that moves effective guard, execution, and quiescence from `Unknown` to an observed state.
4. Lease identity fields, expiration semantics, expected generation/control revision, command receipt/replay, and typed stale/blocked errors.
5. Public barriers or observable signals for a provider/tool writer in flight.

Do not create local shadow DTOs. If a required public seam is absent or unacknowledged on the exact candidate, mark the row blocked and do not test a private substitute.

## Requirement-to-check matrix

| ID | Public Runtime path and setup | Required observation | Adversarial case and failure criterion |
|---|---|---|---|
| U7a-P1 Complete roster | Create a temporary project with seats across pods and ungrouped seats, including running, dormant, failed, unassigned, and no-mission cases. Call `seat_view_snapshot` through Runtime. | Require snapshot `availability == Available(())` before treating the roster as complete. Check each project seat exactly once, stable IDs, generation/lifecycle/task/run/route fields, snapshot `observed_at`, usage coverage and explicit unknown/unavailable provenance. Unknown cost is not zero. Do not assert a separate freshness field unless one exists on the candidate API. | Reorder, remove, and replace a seat while reading. No stale row may target the replacement occupant; partial/unavailable snapshot, omission, or duplication fails completeness. Project-only work must not fabricate a mission total. |
| U7a-P2 Snapshot and durable event replay | Read snapshot/cursor, commit a public Runtime state change, then call `events_after(project, cursor)` and continue from returned `next_cursor`. | The snapshot and durable event page are scoped to the same project. The page contains the committed event once, strictly after the supplied cursor; continuation uses `next_cursor`. | Replay the same starting cursor and verify Runtime returns the same page without mutating state. Read after `next_cursor` at a stable database and verify no duplicate event is returned. Treat numeric cursor gaps as non-evidence of loss. A missing-history signal is only asserted if the candidate contract exposes one. Cross-project reads must not leak rows. UI consumer duplicate suppression is outside this headless Runtime test. |
| U7a-P3 Read-only observation | Repeatedly call the seat snapshot, held-delivery page, and human-lease read while idle and while work is pending. Use transcript/terminal reads only after their public APIs land. | Reads do not wake a seat, claim ownership, deliver held input, mutate the cursor, or acquire human authority. Preserve provisional versus committed data if those streams become public. | Surface unavailable/stale data as unavailable until coherent refresh. Do not infer a live terminal process from archived output. Transcript and terminal subcases remain blocked until public Runtime seams exist. |
| U7a-C1 Separate control axes | Through Runtime, read seat delivery control, change desired policy with expected generation/revision, and read the resulting state and receipt. Read the human lease separately. | Keep desired policy, effective guard, execution/quiescence, lease/revision, and held count distinct. A policy command or stored lease alone is not evidence of effective guard or quiescence. Preserve `Unknown`/`Unsupported` when Runtime cannot observe an axis. | Any result that claims effective control while guard, quiescence, or lease acknowledgement is absent fails. Do not mark takeover complete from desired policy alone. |
| U7a-C2 Takeover barrier | After U6a exposes public writer coordination and deterministic observability, hold a provider response and separately an admitted tool effect behind barriers. Request human control through Runtime. | Effective delivery protection precedes admission of another automatic write. Takeover remains pending until the writer is actually quiescent and a lease is acknowledged for the current project/seat/generation/revision. | An uncancellable effect reports blocked/pending, never controlling. Race guard against an automatic write and assert a serialized winner. Persisted cancellation is not rollback of an already-admitted effect. **Blocked until the public U6a Runtime seam lands.** |
| U7a-C3 Input lease validation | After U6a exposes the public Runtime input gateway, submit human input with the issued opaque lease. | A current lease succeeds only after effective guard and quiescence. | Reject missing, forged, expired, prior-generation, prior-revision, wrong-seat, and revoked leases without admitting input. No raw PTY input handle escapes Runtime. **Blocked until the public gateway lands.** |
| U7a-C4 Competing control clients | Use two logical client IDs against the supported Runtime facade and same active Store coordinator. Issue concurrent lease or policy commands with distinct command IDs and the same expected revision where the API supports CAS; read back the current lease and revision. | Exactly one revision-CAS winner is acknowledged where the candidate contract defines exclusive acquisition; the loser gets the documented conflict/stale outcome and no authority. The acknowledged lease must bind project, seat, generation, control revision, and expiry. | Repeat with stale revision and owner-generation replacement. Do not claim independent simultaneous Store connections; the exclusive coordinator rejects them. If client identity or exclusive acquisition is not represented in the public API, leave this subcase blocked. |
| U7a-C5 Explicit handback and held delivery | Revoke the acknowledged human lease with `set_human_control_lease(..., None)` and update desired delivery policy through the separately versioned policy command as required by the frozen Runtime contract. Inspect both receipts, seat projection, and `held_delivery_page`; exercise `retire_held_delivery`. Resubmit only through the published ordinary public command path. | Handback is not complete until lease revocation and guard-release state are acknowledged and Runtime observes automatic delivery as safe to resume. Lease revocation does not implicitly change desired policy, and desired policy does not prove effective guard. Previously held messages remain held for explicit review and are only submitted as a new deduplicated command or retired with audit. If effective guard remains `Unknown`/`Unsupported`, delivery stays blocked and the row remains incomplete. | Replay handback and verify receipts without duplicate transition. Focus loss, view close, timeout, process exit, Stop, and restart never implicitly release or flush held input. Keep any unavailable resubmission path blocked. |
| U7a-C6 Restart and stale lease | After U6a supplies a public child-process checkpoint contract, persist effective guard/lease in the same temporary SQLite project, terminate only the child at the explicit checkpoint, and construct a fresh Runtime. | Startup protection is observable before automatic writers start; the previous process-local lease is invalid; explicit reacquisition/handback is required. | Assert no automatic dispatch or held-input flush before explicit action. No fixed sleeps as crash barriers and no exactly-once claim for an uncertain external effect. **Blocked until the child Runtime seam lands.** |
| U7a-O1 Optional OpenAI working-provider path | Only on an explicitly authorized macOS host, use Hull SIWC through the real OpenAI adapter and public Runtime for one bounded action. | Record the live result separately from scripted tests. Read persisted SQLite tool/usage rows if the runner retains them; cost is proven only by a non-`None` persisted cost and catalog revision. | If auth, consent, host identity, tool format, or pricing is unavailable, record the precise stage and stop. This optional provider run does not substitute for control-barrier checks and is never CI. |
| U7a-X1 Negative controls | Through public Runtime, exercise stale project/seat/generation/revision and malformed/unauthorized actions available on the candidate. | Typed denial/failure and receipt/event state are durable where specified; no unauthorized input or tool dispatch occurs. | Verify zero side effects before admission. Preserve `Unknown` or reconciliation-required state after ambiguous admitted effects. Leave a negative control blocked if its public operation does not exist. |

## Execution and pass criteria

1. Rebase the QA test branch on the exact merged U1b and U6a candidate. Record candidate SHA, OS/build profile, pinned Rust version, and acknowledged signatures in the test PR. U6a is currently open, so U6a-dependent rows remain blocked until that gate closes.
2. Implement only QA-owned files `crates/runtime/tests/seat_projection.rs` and `crates/runtime/tests/seat_control.rs`. Reuse the existing owned-child harness only if its public checkpoint contract fits. Coordinate any fixture seam or dev-dependency change with the Runtime owner first.
3. Run exact target tests through production Runtime and temporary SQLite, then `cargo fmt --all -- --check`, `cargo test --locked -p hull-runtime --all-targets`, and `cargo clippy --locked -p hull-runtime --all-targets -- -D warnings` under the shared Cargo mutex and repository-required toolchains. Record exact commands, exit codes, and per-case names. Run hosted CI for the PR.
4. Mark a matrix row passed only when its expected state/result is observed on the cited SHA. Attach sanitized receipt/event and SQLite observations; include positive and negative paths. Source inspection and aggregate test count alone do not close a row.
5. Keep OpenAI out of default CI. Any opt-in live path records exact merged command/flags, Hull-owned SIWC consent, provider/model, redacted result line, exit code, UTC timestamps, stored tool/usage rows when available, and the redaction boundary. Distinguish live evidence from scripted-provider cases.
6. Hand U7b the exact accepted Runtime SHA and public behavior map. U7a does not close U7b screenshots, accessibility, actual app focus/IME, complete PTY UX, macOS sleep, or frame/startup budget requirements.

## Evidence record template

For each run record:

- requirement IDs and test/example name;
- immutable source SHA and whether the tree was clean;
- exact command, rustc/toolchain, OS, start/end UTC, and exit status;
- fixture type or actual OpenAI SIWC path, provider/model, and invocation count;
- observed public Runtime receipt/event/cursor and reopened SQLite state;
- control state before/after, redacted lease scope, and held-delivery result;
- failure-injection point and typed result, including absence of side effects;
- artifact path/review owner and explicit limitations.

No secrets, tokens, authorization URLs, headers, or private prompts belong in the report or committed artifacts.
