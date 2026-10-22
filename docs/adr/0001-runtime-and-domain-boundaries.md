---
title: One runtime and project-scoped work
created_at: 2026-10-21
kind: adr
---

# ADR 0001: One runtime and project-scoped work

Disposition: accepted 2026-10-21.

Architecture accepted after independent review of PR #6 and merge of workspace PR #12. Implementation evidence remains subject to the slice acceptance gates, not implied by this disposition.

## Context

Hull needs one coherent Rust app, optional missions/slices, durable seats and an advisor-facing decision flow. Copying whole applications or using UI-owned state as the domain would fragment ownership. [GOAL.md](../../GOAL.md) is the product source. [Zeron's engine/viewport separation](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/ARCHITECTURE.md) and [Goose's explicit agent/session/provider managers](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/agents/agent.rs), inspected 2026-10-21, support separating execution and presentation without copying either topology.

## Accepted decision

Adopt the six-crate graph in [architecture/README.md](../architecture/README.md). Keep the domain as plain typed values, store as transactional adapter, provider/MCP integrations behind normalized contracts, runtime as the only command/effect authority and GPUI as a viewport. Use an in-process boundary first. Async execution must not block the UI thread. Do not embed another harness framework beside Hull's.

Use the [domain contract](../architecture/domain.md): every task/run has a project, mission and slice are optional with validated ancestry. Task captures the outcome, QueueItem the transferable owned obligation. Handoff preserves task identity and commits close/successor/wake together. Multiple subtasks use multiple tasks, not competing leaf owners. Decision inbox and routines later enter this same work contract.

A seat persists across occupants. Generation fencing distinguishes a successor from a stale process. Resume joins authored files/checkpoints with typed operational state, not rendered chat. Initial models implement only foundation needs, while later entity relations remain documented.

## Alternatives and consequences

- Reject a mandatory mission hierarchy: it fails ad-hoc work directly.
- Reject importing Zeron RPC/sync or OpenRig's daemon/tmux/CLI stack: those are source-project solutions, not current Hull needs.
- Reject a crate per future feature: it creates scaffolding before requirements are proven. Add a boundary only when the feature requires one.
- Tradeoff: a single runtime needs disciplined command/query APIs and cancellation tests. It must not become an unstructured god object.

## Acceptance before implementation

Reviewer checks all domain relations against GOAL.md, especially project-only work, advisor routing and preserved handoff lineage. A separately assigned implementer creates the empty workspace and macOS CI. Its Cargo dependency graph must be acyclic and match the documented direction. Feature tests are planned in [validation.md](../architecture/validation.md), not claimed here.
