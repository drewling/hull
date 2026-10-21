# Missions and ad-hoc work: structure without ceremony

Research date: 2026-10-21 UTC. Scope: GOAL.md requirements 6 and 9, informed by OpenRig, Crews and InstantSME. Foundation defines identifiers and ownership in slice 03. Workflows ship in slice 05. No product code or mandatory methodology is proposed here.

## Finding

Make a project-scoped work item the unit of obligation. Mission and slice associations enrich it, rather than gate its existence. Keep routing, claim, handoff, blocking and evidence identical for ad-hoc and mission work. This combines OpenRig's typed queue history [O1] with the independent task-first patterns in Plane [P1] and Vikunja [V1], while preserving GOAL.md's stronger requirement that missions and slices be optional.

## Current open-source shortlist

| Example | Revision and source date | What to take | What not to take / licence |
| --- | --- | --- | --- |
| OpenRig | Remote owner fork `tayoonabule/openjig`, revision `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`, inspected 2026-10-21 | [Queue repository and transition log][O1]: explicit owner, transactional handoff, closure reason and lineage. Project source resolution rejects paths outside the selected root. | Apache-2.0. Translate semantics into Rust, not the daemon/CLI/tmux architecture or its historical schema migrations. |
| Plane | `6c16585c81bac84d8ce67110c70a69b1bf07f10b`, 2026-10-19 | [Issue model][P1] and [cycle relation][P2]: work items remain first-class while cycle/module membership is a separate concern. | AGPL-3.0. Study behavior only, do not copy code into Hull. Do not import a web-service stack, sprint machinery or dashboards. |
| Vikunja | `8cc484412b153c6be04c202631fe657247201be3`, 2026-10-21 | [Task model][V1] explicitly requires a project ID. Useful minimal counterweight to large planning hierarchies. | Main source AGPL-3.0-or-later, `desktop/` GPL-3.0-or-later. Behavior reference only. Its repeat-by-reopening-task semantics are not Hull routine-run history. |

Dates are inspected commit dates or an explicitly dated local inspection, not release recommendations. The general search-engine attempt was degraded by rate limits/CAPTCHAs, so this is a fit-based shortlist from directly read current primary sources, not a claim of exhaustive discovery.

## Public source map

Remote OpenRig owner-fork repository `tayoonabule/openjig` at revision `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`. The separate local working checkout is named `openrig` and contains uncommitted edits; it is not the citation baseline. Exact public paths at the pinned revision are linked in [O1].

- `packages/daemon/src/domain/queue-repository.ts`: `claim`, `handoff`, `handoffAndComplete`, ownership checks, typed closure and transaction boundaries. A handoff creates a successor with lineage. Claim records the occupant generation, not just a reusable seat name.
- `packages/daemon/src/domain/queue-transition-log.ts`: immutable transition history, semantic events derived from typed state, and explicit warning against deriving event meaning from prose.
- `packages/daemon/src/domain/workspace/project-read.ts`: catalog-selected project identity, manifest reading and realpath-based project boundary checks.
- `packages/daemon/src/domain/scope/types.ts`: mission/slice information and stable scope references. Do not retain the release-shaped ID convention as a constraint on ordinary work.
- `packages/daemon/src/routes/scopes.ts`: read/projection seam. Authored progress text is display content, not the source of acceptance counts.

Local bundle: `/Users/light/Downloads/omnigel-sharing-bundle-0.1.0`, prepared 2026-10-16. `PROVENANCE.json` identifies Omnigel 0.1.0, Crews 0.2.1 and the unversioned InstantSME snapshot, whose protocol hash is `92ff5e56ba1927418fe73163bceefe5cb68b31af6ee59e42dd7d0c68c246fd2e`.

- `packages/crews/skills/crews/SKILL.md` and `references/execution.md`: begin from the desired outcome, separate authority from delegation, define acceptance, use the smallest credible team, and preserve continuity through checkpoints.
- `packages/instant-sme/skills/instant-sme/SKILL.md`: role-generation protocol. Treat role formation as a capability separate from task assignment, not a requirement that every ad-hoc item create a new seat.
- `packages/omnigel/docs/architecture.md`: separate method, host capability, execution evidence and actual authority. It explicitly disclaims distributed exactly-once delivery.

The bundle README says no open-source licence is inferred or added. These are conceptual research inputs only. Do not copy their text, Python helpers or protocols into Hull until reuse rights are established and recorded. This limitation does not block original implementation of the required outcome.

## Recommended contract for slice 02

These are Hull proposals supported by the references, not existing behavior.

1. **Required project, optional planning scope.** Every obligation belongs to a stable project and owner seat. A mission may be absent. A slice may be absent. When a slice is present, validate its parent mission and project rather than accepting inconsistent independent IDs. Creating a project-only task must not silently create a mission, slice or fake backlog mission. Basis: required project identity in [V1], separate grouping in [P1]/[P2], and the explicit user requirement.
2. **One lifecycle and one history.** Create, claim, act, block/resume, hand off and finish use the same core regardless of scope. A handoff must atomically close/transfer the original obligation and record the successor, so no task disappears between seats. A delivery receipt is not acceptance. Basis: OpenRig's queue and typed history [O1], and Plane's separation of issue state and grouping [P1]/[P2].
3. **Small assignments can stay small.** Capture outcome, project, assigned seat and observable done condition first. Reveal mission/slice, dependencies and review requirements as optional fields. Use an existing appropriate seat unless the work genuinely requires a new role. Basis: project/task separation in [V1], task-first capture in [P1], and the local Crews outcome-first principle. No arbitrary team-size or method defaults are copied from the bundle.
4. **Keep intent and operational state distinct.** Authored specs/checkpoints are durable, inspectable files. Runtime state and transition receipts live in the shared store. Store a source reference/revision so a stale checkpoint cannot overwrite current work state. Counts and readiness derive from typed records, not natural-language status claims. Basis: OpenRig's scopes projection and log [O1], and Plane's explicit issue activity/state records [P1].
5. **Escalations preserve origin.** A question from a task routes through its lead to the advisor inbox while retaining project, seat, obligation and blocker IDs. The answer resumes the correct originating obligation without requiring a mission. Scheduled work must enter the same queue, not a second task system. Basis: OpenRig's routed queue semantics [O1] and the task-first state models in [P1]/[V1], applied to GOAL.md's inbox requirement. Scheduling and inbox presentation are specified separately.

## Mobbin evidence: inspected images, not metadata guesses

Mobbin MCP was authenticated after an initial failure. The following actual images were downloaded and visually reviewed on 2026-10-21. They are interaction references, not open-source code or assets licensed for redistribution.

- [Linear new issue][M1]: compact modal with title and description, a single row of status/priority/assignee/project chips, and one primary creation action. The background project remains visible. Take the immediate work capture and small metadata surface. A static screenshot does not prove keyboard shortcuts or optional-field validation.
- [Linear new project][M2]: distinct larger modal with project name, summary, properties, description and a collapsed milestones row. Take the distinction between lightweight issue capture and deliberate project setup. Do not copy its large modal as the mandatory entry path for every task.

Combined with [P1] and [V1], these support a keyboard-first quick-work action in the current project with optional scope chips. Hull's actual focus order, project switching, accessibility and empty states still need slice 04/05 verification. No screen here proves Hull's eventual implementation quality.

## Acceptance implications

- Create and complete work inside a project with no mission or slice. Restart before completion and recover its owner, checkpoint and result.
- Reject a slice from a different project/mission. Moving or adding scope later must preserve task identity, evidence and handoff lineage.
- Concurrent claims and a stale occupant must not produce two authorized owners. Interrupt a handoff transaction and verify either the original or the committed successor remains owed, never neither.
- Block project-only work, answer it through the single decision inbox, and verify only that task resumes. Repeated answer delivery must not execute its continuation twice.
- Define a task's done condition, attach actual result evidence, and distinguish created, delivered, completed and accepted states. Test that authored text saying "done" cannot manufacture acceptance.
- At UI implementation time, verify keyboard-only quick capture, visible selected project, cancellation without side effects, and return focus. Compare screenshots to the two references above.

## Open decisions and limits

Slice 02 chooses exact IDs and storage mapping. A private, authored project can be file-backed without exposing all files as trusted instructions. Role-generation quality, live connector behavior, fairness under load and end-to-end queue guarantees were not tested in this research. No product source was ported. Attribution belongs in `docs/PROVENANCE.md` when ports actually happen.

[O1]: https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-repository.ts "OpenRig owner fork pinned at public revision; Apache-2.0"
[P1]: https://github.com/makeplane/plane/blob/6c16585c81bac84d8ce67110c70a69b1bf07f10b/apps/api/plane/db/models/issue.py "Plane issue model, AGPL-3.0"
[P2]: https://github.com/makeplane/plane/blob/6c16585c81bac84d8ce67110c70a69b1bf07f10b/apps/api/plane/db/models/cycle.py "Plane separate cycle relation"
[V1]: https://github.com/go-vikunja/vikunja/blob/8cc484412b153c6be04c202631fe657247201be3/pkg/models/tasks.go "Vikunja task model, AGPL-3.0-or-later"
[M1]: https://mobbin.com/screens/ffa2e456-85c7-4005-b361-de79dc6b6dc7 "Linear new issue screen, reviewed 2026-10-21"
[M2]: https://mobbin.com/screens/cc38a735-233a-425e-b85d-87574c9f93af "Linear new project screen, reviewed 2026-10-21"
