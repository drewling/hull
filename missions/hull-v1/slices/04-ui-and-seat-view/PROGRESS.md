# Progress: UI and seat view

State: in progress. UX authority: [docs/design/ia.md](../../../../docs/design/ia.md).

## Acceptance gaps

- No release-app or real-model acceptance run has been performed. Current Runtime and Store unit coverage does not close end-to-end evidence for lead admission, stale-source conflict, retry pinning, staged recovery and undo invalidation.
- Release-app takeover, handback and composer typing-guard proof, including keyboard and pointer interaction, remain open. A SeatView GPUI regression checks that Unknown blocks send and preserves the draft; the explicit Refresh action and mounted refresh remain unverified. Runtime tests do not substitute for this journey.
- Review current release screens and awkward states against Zed and Zeron in light and dark. Project overflow actions, multi-pod and mission/slice routes, and project reordering need the relevant current evidence. The #1105 sidebar badge is available only for the currently loaded project; other project rows and Pod/Ungrouped headings have no count, and project/mission counts use separate snapshots that may briefly disagree. These badge states remain visually unverified. The #1003 project-row menu fix uses stable ProjectId identities and resolves reorder targets from current items; its focused regression covers order changes while the menu remains open. Mounted open-menu interaction and near-bottom placement remain unverified.
- Measure launch-to-usable-shell under 500 ms median against a displayed frame; the readiness event alone is not presentation evidence.
- Complete first-run onboarding checks for project/provider setup, skip and resume, picker cancellation/failure, unavailable provider, preserved draft, keyboard use and narrow light/dark states.
- Main-lead owns final review and slice acceptance after the evidence is available. Historical captures and test results do not close these gaps.

## Next

1. Validate the portable instruction updater through the production caller, including source conflict, retry, staged recovery and undo invalidation; report any real-model acceptance separately.
2. Regrade the current projects-first sidebar, including multi-pod, Ungrouped and mission/slice routes.
3. Complete the release-app interaction, performance, onboarding and visual evidence, then obtain independent review.
