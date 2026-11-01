---
id: OPR.99.0.18.7
slice: 07-repository-and-team-friction
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Make repository guidance and navigation easier to find and use, grounded in actual team friction."
depends_on: ["OPR.99.0.18.6"]
---

# Slice 07: Repository and team friction

Owner: design-architect, coordinating affected owners through main-lead. Queue after current quality/feature work and coordinate with the existing final documentation pass. This is planned work, not a claim that inventory or acceptance is complete.

## Outcome and work

Repository guidance, names and folders have discoverable authoritative homes. Reconcile stale or duplicated instructions against shipped behavior. Address only evidenced team friction in finding guidance, navigation, build/test or worktree coordination.

1. Check the actual files, entry points, links and consumers behind each reported problem. Separate observed friction from hypotheses and identify the affected owner.
2. Propose the smallest useful correction and one authoritative source. Coordinate moves or workflow changes with affected owners without interrupting active work or adding a gate.
3. Before changing or deleting material, check known links, scripts, mission registrations and active worktrees. Keep useful links and history. Delete obsolete duplicates only after consumers are reconciled. Do not archive copies or reorganize for its own sake.

## Proof contract

- [ ] Each chosen change is tied to a real friction observation, source path, consumer and owner. No speculative reorganization.
- [ ] Changed guidance matches shipped behavior and affected references/consumers work. Active work and history remain intact.
- [ ] A real navigation or workflow check demonstrates the selected improvement. Report remaining gaps without claiming unrelated improvements.
