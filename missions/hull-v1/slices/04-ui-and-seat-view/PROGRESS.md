# Progress: UI and seat view

State: in progress. UX authority: [docs/design/ia.md](../../../../docs/design/ia.md).

## Acceptance gaps

- No release-app or real-model acceptance run has been performed. Runtime and Store coverage now includes production-caller stale-source conflict, retry pinning, undo invalidation, and persisted pending staged-write recovery through Runtime startup reconciliation. It does not close end-to-end evidence for lead admission or the release-app journey.
- Release-app takeover, handback and composer typing-guard proof, including keyboard and pointer interaction, remain open. A SeatView GPUI regression checks that Unknown blocks send and preserves the draft; the explicit Refresh action and mounted refresh remain unverified. Runtime tests do not substitute for this journey.
- Review current release screens and awkward states against Zed and Zeron in light and dark. Project overflow actions, multi-pod and mission/slice routes, and project reordering need the relevant current evidence. The #1105 sidebar badge is available only for the currently loaded project; other project rows and Pod/Ungrouped headings have no count, and project/mission counts use separate snapshots that may briefly disagree. These badge states remain visually unverified. The #1003 project-row menu fix uses stable ProjectId identities and resolves reorder targets from current items; its focused regression covers order changes while the menu remains open. Mounted open-menu interaction and near-bottom placement remain unverified.
- Measure launch-to-usable-shell under 500 ms median against a displayed frame; the readiness event alone is not presentation evidence.
- Complete first-run onboarding checks for project/provider setup, skip and resume, picker cancellation/failure, unavailable provider, preserved draft, keyboard use and narrow light/dark states.
- Main-lead owns final review and slice acceptance after the evidence is available. Historical captures and test results do not close these gaps.

## Next

- Slice 04 Next item 1: `cargo test -p hull-runtime --lib portable_instruction_update -j 2` passed (3 tests), including recovery from a persisted Pending snapshot and staged write through Runtime startup reconciliation. The regression verifies the updated file is installed, the staged write clears, and the updater's undo-unavailable snapshot is discarded. The production-caller update still reports that undo is unavailable, and its Store undo-round query confirms the installed update is not left available for undo. The stale-source regression also passed: the caller rejects a changed source and a retry without a fresh read while preserving the external edit. `CARGO_TARGET_DIR=.hull-target-staging cargo test -j 2 -p hull-store --test portable_source_write` passed (6 tests), covering stale-source and changed-reference conflicts, staged-write conflict preservation, replay-once behavior and reopen/crash recovery. `cargo fmt --all` and `git diff --check` pass. Strict Runtime Clippy with `-D warnings` is being rerun on the staging-based delivery branch and is not yet verified. Runtime startup reconciles staged writes before rejecting leftover pending mutation snapshots. Release-app and real-model acceptance remain open.
1. Complete release-app and real-model acceptance separately. Runtime unit regressions do not substitute for that end-to-end evidence.
2. Regrade the current projects-first sidebar, including multi-pod, Ungrouped and mission/slice routes.
3. Complete the release-app interaction, performance, onboarding and visual evidence, then obtain independent review.
