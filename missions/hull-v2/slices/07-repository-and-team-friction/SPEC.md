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

Owner: design-architect, coordinating affected file and workflow owners through main-lead. Queue after current quality and feature work, coordinated with the existing final code-aligned documentation pass. Genuinely non-overlapping idle capacity may inventory and propose earlier without interrupting assigned work. This slice is planned, not active implementation or acceptance.

## Outcome

Repository Markdown, naming and folder structure have a discoverable, single authoritative home for each contract, with stale or duplicate guidance reconciled against shipped behavior. Large mixed-behavior files, including tests, and loose flat files are easier to navigate through cohesive, meaningful boundaries. Agent-team friction in finding guidance, navigation, build/test or worktree coordination is addressed where actual evidence warrants it. Avoid reorganizing for its own sake or creating parallel instruction sources.

## Work and safeguards

1. Inventory tracked Markdown, names, directories, entry points and links, plus navigation friction in large mixed-behavior files, including tests, and loose flat files. Identify authoritative documents, duplicates, stale guidance and navigation gaps against current code and active mission work. Gather specific agent-team friction from actual work evidence and affected owners, distinguishing observations from hypotheses.
2. Propose a short, prioritized mapping from each observed problem to its single source of truth, affected consumers and smallest useful change. Coordinate proposed moves or workflow changes with affected owners before execution. Do not invent a new gate or block active work.
3. After the queued work settles, make cohesive changes with the code or workflow they describe. Split or group files incrementally along meaningful behavior boundaries, not for size alone or as a sweeping rewrite; preserve behavior and test coverage and coordinate the affected owners. Before deleting or moving anything, check repository references, links, scripts, mission registrations and other known consumers, including active branches/worktrees; preserve working links and git history, and coordinate active work. Delete obsolete duplicates only after their consumers are reconciled. Do not archive copies.

## Proof contract

- [ ] Inventory and proposal identify actual source paths, consumers, evidence and owner for each chosen change, with one authority per contract and no speculative reorganization.
- [ ] Changed guidance matches shipped behavior; affected owners have coordinated changes and verified references, links, scripts and mission registrations. Active work and history remain intact.
- [ ] Changed file boundaries improve navigation along meaningful behaviors, including tests where relevant. Affected owners coordinate each incremental change; existing behavior and test coverage are preserved and checked. No arbitrary size-only moves or sweeping rewrite.
- [ ] At least the chosen, evidence-backed discoverability or coordination friction is demonstrated improved by an appropriate real navigation or workflow check. Report what was checked and any unresolved gaps without claiming unrelated improvements.
- [ ] Report tracked Markdown file, line and byte counts before and after alongside remaining discrepancies. Reuse the existing final documentation checklist rather than creating a second authority.
