# Progress: UI and seat view

State: in progress. UX authority: [docs/design/ia.md](../../../../docs/design/ia.md).

## Built

- Keyboard-first app shell, Cmd-K palette, native menus, project sidebar, Project Home, Inbox, New Work and seat view.
- Runtime-backed project, seat, work and decision views with bounded loading, empty, unavailable and error states.
- The project sidebar shows a nonzero Needs you count only when the loaded, unsnoozed page is complete; unknown and partial totals stay blank. The Missions heading no longer presents the number of missions as an open-question count. Source-level change only; release-app visual review remains open.
- The release footprint runner now measures the production `hull-app` with real SQLite at one and ten durable seats. On 2026-11-03, five samples each produced median ten-second idle RSS of 114,480 KiB and 116,880 KiB respectively, with 266.7 KiB per added seat; startup is measured only to database open. Full ranges, host/build provenance and the raw CSV hash are in [the footprint baseline](../../../../docs/qa/footprint-baseline.md). This does not close the separate displayed-shell readiness gap below.
- The no-project main area offers Open folder through the existing project picker, with picker errors shown beside the action. Native interaction and visual proof remain open; this is not the full onboarding screen.
- Store-backed lead seat-instruction content revisions use a staged journal with full old-source-reference CAS and restart-safe recovery. The Runtime facade now exposes a lead-only updater for existing portable sources; Runtime coverage exercises read-before-update and retry generation pinning, while Store coverage exercises CAS and staged recovery. Updates invalidate undo state when the source revision changes. The updater is split into validation and staging helpers so strict Clippy can remain enabled; acceptance evidence and open gaps are unchanged.
- `project.create_seat` accepts inline instructions or a project-relative `instructions_path`. The file contents become the seat's durable first work message. Runtime tool-dispatch tests cover in-project persistence and traversal rejection.
- Seat takeover and handback flow with an explicit control request, active-run drain, confirmation and handback. Runtime coverage proves held messages replay once after handback; the production composer guard is implemented. Ordinary sends pause when the current run is Unknown, preserving the draft; only explicit recovery commands bypass the guard. Unknown status now has seat-specific copy and a manual Refresh action; focused send-policy coverage does not verify mounted refresh behavior. Release-app proof remains open.
- Accessible keyboard paths, focus handling, project switching and project/seat navigation. Project Home shows confirmed scope, lists navigable mission child slices with nonzero projected waiting-on-you counts and an empty state, and distinguishes recorded activity from live activity when Runtime cannot confirm execution.
- New Work's Routine toggle now has a visible selected treatment while retaining its accessible label and keyboard behavior. The focused composer regression verifies toggling preserves the prompt; a shared-dev capture confirms the off and on appearances.
- Project Home's "See all in Inbox" opens the active project's Needs you inbox; the global Inbox remains all-projects scoped.
- PR #1065 restored Recently done accepted-work rows and linked completion reports; evidence is shown only when it matches the accepted report. A Retry key-handling test passed before rebase, not an in-app keyboard proof. Current detail, legacy and unavailable-state frames remain unverified.
- Recently done completion reports resolve seat actor IDs against the current project-scoped seat snapshot and fall back to “a seat” when the seat is unavailable or no longer present. This is current-name attribution, not historical naming; focused actor-label coverage is added, while mounted visual proof remains open.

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
