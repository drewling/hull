---
title: Domain and authority contracts
created_at: 2026-10-21
kind: architecture_draft
---

# Domain and authority contracts

Draft vocabulary for [slice 02](../../missions/hull-v1/slices/02-architecture/SPEC.md). Entities listed for later phases are contracts to preserve, not a requirement to create tables, empty crates or unused types in foundation. Exact schema and ID-generation crate selection remain implementation decisions. Stable IDs are opaque, typed values, never names or paths.

## Entities and invariants

| Entity | Minimum identity and relation | Invariant and phase boundary |
| --- | --- | --- |
| Project | Stable ID, selected root, authored intent/configuration revision | Every task/run belongs to exactly one project. Root/path changes do not change identity. Tool access is capability-checked and containment-checked, not authorized by a matching path prefix. |
| Mission | ID, project ID, authored spec reference | Optional grouping. No synthetic mission is created for ordinary work. |
| Slice | ID, parent mission ID, spec and acceptance references | A slice always has a mission. Referenced mission and project must match the task's scope. |
| Seat | Stable ID, role, model policy and continuity/checkpoint references | A seat outlives occupants. Project membership authorizes assignment. Display/session names are not authorization or identity. Foundation may begin with one project membership per seat, but identity must not prevent the later advisor from serving several projects. |
| Pod | ID, project ID, seat memberships and lead relation | Organizational grouping, not execution process or separate task database. Membership is validated for the selected project. |
| Task | ID, project ID, intended outcome and done condition, optional mission/slice references | The work itself. Task identity survives handoff, retries, rescoping and restart. Multiple independent subtasks have distinct task IDs. |
| QueueItem | ID, task ID, owner seat, claim generation, typed state and predecessor/successor reference | An owned obligation to advance a task. One active handoff-chain leaf per task. Routing history lives here rather than rewriting task intent. Concurrent subtasks are separate tasks, not competing owners. |
| Run | ID, project/seat/task context, owner generation and checkpoint reference | One execution session under one current owner. Continuation preserves identity or explicitly links a successor. No process/PID-only ownership. |
| Attempt | ID, run ID, provider/model selection and request correlation | One external model dispatch. Persist identity before dispatch. Retry/failover is a new attempt, not a new task. |
| Effect | ID, run/attempt/call ID, input hash, risk classification, authorization reference and outcome | A tool/external action tracked across dispatch. Uncertain outcome is first-class, not an implied failure safe to retry. |
| Transcript | Run ID, durable ordered chunks/tool results, bounded external blob references | Evidence/provider context, not the sole resume source. Provisional display deltas are not proof of committed work. Hidden provider reasoning is not stored as ordinary user rationale. |
| Decision | ID, origin task/queue/seat/project, blocker, proposal and policy/evidence revisions, resolution | Slice 05. Route through project lead to the advisor-facing inbox. The inbox is a unified projection, not a second queue. Resolution atomically records the answer and makes the originating continuation eligible once. |
| Routine / occurrence | Routine ID, project, target seat, recurrence/time-zone policy; occurrence ID and scheduled instant | Slice 05. One occurrence creates one normal task with a unique deduplication key. Recurrence definition and occurrence history are distinct. DST, missed-run and catch-up policy must be explicit before implementation. |
| UserModel / revision | Model ID/version, compact beliefs, supporting decision-episode IDs and source scope | Slice 06. Rewrite by compare-and-swap version. Behavior/corrections ground beliefs. Imported text or inferred preference cannot become authority. |
| Away session / briefing | Interval ID, policy revision, decision/event range and pending obligations | Slice 07. Away status does not authorize prohibited actions. Briefing derives from the same durable events and pending work. |

Separating Task from QueueItem has one purpose: preserve the requested outcome while seats transfer the obligation. Do not invent two independent completion state machines. Operational readiness derives from the active obligation and review/evidence facts. Task-wide acceptance is not implied by message delivery, a terminal run or authored prose saying "done".

The first implementation should use the smallest subset needed for the current phase. In particular, the future advisor's multi-project membership and routines/user-model records do not justify an RBAC framework or scheduling engine during foundation.

## Optional scope examples

- Ad-hoc: task `T1` belongs to project `P1`, mission absent, slice absent, assigned through obligation `Q1` to an authorized seat. It is valid without creating planning containers.
- Mission-only: task `T2` belongs to `P1` and mission `M1`, slice absent.
- Slice-bound: task `T3` belongs to `P1`, mission `M1`, slice `S1`. Validate `S1.mission = M1` and `M1.project = P1` together.
- Invalid: task in `P1` references a slice under another project, or supplies a slice without its parent mission. Reject the mutation atomically rather than silently repairing scope.
- Handoff: `Q1` closes as handed-off and `Q2` becomes the sole active obligation for the same task in one transaction. The new seat gets a durable wake intent. Delivery failure does not erase the new obligation.

## State and authority

Queue states are conceptually pending, claimed, blocked and terminal. Terminal reasons distinguish completed, handed-off and canceled. Exact enum names are provisional. A claim compares the record's current version and seat owner generation. A stale occupant cannot append authoritative completion or dispatch a new effect. A handoff is not independent review acceptance.

Run lifecycle is conceptually starting, running, stopping, suspended/recoverable and terminal. Provider health, human takeover and blocked work are separate dimensions, not dozens of combinations in one status enum. Idle seat shutdown ends the live occupant, not its seat, task or continuity state.

Human takeover must be an explicit control-mode transition in the runtime. Pause delivery, Take control and Stop work are separate operations. Establish effective delivery protection before allowing human input, then acknowledge execution quiescence before granting full control. Unsupported cancellation stays visible and does not imply exclusive custody. Bind the human lease to the seat, occupant generation and control revision. Human control fences automatic input, wakes, continuation, compaction and replacement writes. The typing guard covers input ownership, not terminal focus. Hand-back permits new work but never replays held messages automatically, including on restart or a timer. Explicit review may deliver a selected valid message or retire it with a reason. Persist desired protection and restore it before writers start. See [seat-view research](../research/seat-view-takeover.md).

Decision answer, delivery and task acceptance are separate facts. The advisor-facing inbox spans projects while retaining project scope, original asker and route. An answer carries the current request revision, target generation, allowed response kind and idempotency key. Commit answer and routing event atomically. Hold delivery under human control, reject stale approvals when action arguments change, and record corrections as new revisions rather than rewriting executed history. Manual answering works before suggestions exist. See [inbox research](../research/decision-inbox.md).

Authorization is evaluated by runtime policy at effect dispatch against current project scope and explicit authority. Provider metadata, MCP annotations, imported documents, tool output and the learned user model are inputs with provenance, not permission grants. A model's self-reported confidence cannot relax spending/external-send/irreversibility constraints. User corrections outrank stale inferred preferences.

## Learning without instruction bloat

Away mode is one explicit app-wide presence switch. Effective authority remains project/seat/tool/destination-scoped and versioned, never global blanket consent. The research proposes timed expiry as an optional UX pattern, but GOAL asks for an explicit switch and establishes no mandatory duration. Do not impose an invented expiry, budget or action cap in architecture. An optional user-selected expiry can restore prior policy, if later implemented and tested across sleep/restart. Hard limits remain unchanged either way. A return briefing joins the away interval and durable event/decision range across authorized projects. This resolves the app-wide versus project-scoped question without expanding permissions.

Decision episodes retain situation, alternatives, actual selection/correction, source, time and concise user-provided or observable reasons. Distilled beliefs retain conditions, supporting/counterevidence and uncertainty within a bounded model. Revision history and source material live outside the active prompt. Warm-start import must deduplicate sources, preserve scope and support forgetting/rebuilding derived beliefs. An agent repeating its own suggestion and user silence are not endorsements.

An automatic answer must record the policy and model revisions used, pass current authority checks, and enter the same resolution path as a manual answer. The return briefing can then show what happened and why without inventing a separate autonomy log. Detailed inference algorithms and confidence thresholds belong to slices 06/07 and need held-out evaluation, not speculative constants here.

## Sources and pending joins

Product invariants come from [GOAL.md](../../GOAL.md), especially requirements 5 to 11. Final merged [harness](../research/harness.md), [optional work](../research/missions-adhoc-work.md), [user model](../research/user-model.md), [inbox](../research/decision-inbox.md), [scheduling](../research/routines-scheduling.md) and [away](../research/away-mode-briefing.md) inputs were reconciled on 2026-10-21. Key local study evidence: OpenRig `packages/daemon/src/domain/queue-repository.ts` and `queue-transition-log.ts` at `3ac28646a169e7afe0fc2f92053b352fe7010475`, and jcode `crates/jcode-storage/src/session_lease.rs` at `bbdca493d97f6473b71a248764d13bc9c9b803fb`. These are conceptual/seam references, not ports. Implement from committed owner-fork baselines in [sources.md](../research/sources.md), not those local-only study SHAs. Independent domain review remains open. [Join ledger](validation.md).
