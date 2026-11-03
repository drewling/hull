---
id: OPR.99.0.17.12
slice: 12-harness-completeness
mission: hull-v1
status: active
stage: wip
created: 2026-10-25
intent: "Finish the essential seat harness gaps, starting with durable todos that the seat, user and lead can see."
depends_on: ["OPR.99.0.17.11"]
---

# Slice 12: Harness completeness

Runs after slice 11. This is planned work, not evidence that the tools or screens exist. The [one-switch autonomy contract](../../../../docs/architecture/autonomy.md) and existing project-root checks remain unchanged. No second harness, queue or approval system.

## Scope decision

The source-backed [harness gap report](../../../../docs/research/harness-gaps.md) is the inventory, not a requirement to reproduce every Jcode tool. Keep durable todos and their visibility/nudge first, then ordinary shell work and shared app/CLI tool reachability. Atomic edit, read-before-edit, undo, search and directory mapping are essential but already belong to slice 10. Slice 12 checks that those tools are actually reachable rather than moving their implementation or acceptance here. In-flight ordinary-tool work continues and counts where it meets these requirements.

Primary implementation references, inspected on 2026-10-25: Jcode's [todo tool](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-app-core/src/tool/todo.rs), [persisted todo state](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-base/src/todo.rs) and [shell tool](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-app-core/src/tool/bash.rs). Learn the behavior, not Jcode's swarm or its extra review/assessment machinery. Hooks, skills, slash commands and web search remain V2 per GOAL-V2.md. Browser automation, memory, scheduling and service-specific integrations are not made mandatory merely because the reference tool registry contains them. Routine creation and the Schedule chip stay in slice 10's existing follow-ups.

## Mini-requirements

1. **A seat can maintain a durable plan.** A `todo` tool reads and updates structured items scoped to the stable project and seat, with stable item IDs, content and `pending`, `in_progress`, `completed` or `cancelled` status. A non-empty unfinished plan has exactly one `in_progress` item; an empty or finished plan has none. A blocked current item keeps a short reason, and the seat can select independent pending work as the next active item. Replacement or update validates the complete resulting plan before saving it atomically, records the change in the transcript and returns the saved state. Retrying the same tool call does not duplicate items or lose a newer plan. Restart and context compaction preserve the same plan. Todos describe steps within work, not a second task or ownership queue.
2. **The plan is visible and keeps the seat on track.** The seat view shows that seat's saved plan, current item and completed progress. The project's lead can read each seat's current plan through the existing team oversight and tool path without copying it into a separate list. Empty, loading and failed reads are explicit. The open-todos nudge reads this same persisted state before a seat would finish with unfinished items, points to the active and remaining work and asks it to continue or honestly report a blocker. It is harness context, not a new user message, and cannot restart a cancelled run, release human control or override an explicitly configured headless CLI limit or loop stop. A finished or cancelled plan has no open-todos nudge. Restart does not cause a repeated wake or a model-call loop.
3. **A seat can finish ordinary machine work.** The shared shell tool can run an authored command from the project's checked working directory, not only a fixed executable chosen by the host. It returns stdout, stderr and exit status honestly. Long-running work has a stable task handle with bounded output reads, completion status and cancellation, so the seat can do other work rather than repeatedly starting the same command. Cancellation and app shutdown clean up owned processes or expose an interrupted/uncertain result on restart, never silently report success or launch a duplicate. Preserve existing root checks and run/control ownership. Ordinary builds, tests and local commands have no per-action approval prompt; there is no consequence-based approval hold.
4. **The same essential tools work from the app and CLI.** Both entry points register the same project-scoped built-in tools and configured MCP tools through the existing Runtime. A seat can actually read a file, edit it, search and list the project, run a command and update its plan, with tool results in the transcript and useful failure messages. A configured MCP tool is callable, not merely a configuration record. Failed connections and unavailable tools are explicit and do not fabricate results. Reuse the editing/search work from slice 10 and ordinary-tool work already merged, finishing only missing registration or execution paths.

## Build seam

- `hull-core` defines the small todo DTO and statuses. `hull-store` owns the seat-scoped saved plan and replay-safe changes, using the existing command/event pattern. A new occupant resumes the stable seat's plan, not a session-name copy.
- `hull-runtime` exposes todo read/update and lead reads through trusted project/seat context, injects the open-todos nudge and owns shell execution and task handles. Display labels or tool arguments do not establish sender identity. Existing run, effect, cancellation and human-control fences still apply.
- `hull-app` consumes that projection in the seat view and existing team oversight. CLI and app use the same tool registration. Neither keeps a second authoritative todo list or implements its own process runner.

## Proof contract

These are observable acceptance outcomes under the existing build, review and designer workflow, not new gates or a request for new test files.

- [ ] SIMPLIFY: user and lead see the same plan after restart. Drop the compaction and repeated-update guarantees. A real seat creates and updates a plan, keeps one active item, and the user and lead see the same saved progress. Restart and compacted-history replacement retain it; a repeated update does not duplicate or overwrite newer work. Actual compaction and restart continuation proof remains open.
- [x] An unfinished plan causes the open-todos nudge from saved state; finishing the plan removes it. A blocker is reported honestly, and cancellation, held control and harness stops are not bypassed.
- [x] An ordinary command completes with visible output and exit status. A long command can be observed and cancelled without duplicate execution, and restart shows an honest interrupted result where applicable.
- [x] App and CLI demonstrate the essential built-ins and one configured MCP tool through the real Runtime, including an explicit failure result. Existing slice 10 evidence is reused where it already covers the path. Model paths use one tiny real cheap-model run per AGENTS.md.
- [x] The designer views the todo surface and its empty/error states in the running app. One review approved, fmt green and merged; normal local checks apply to future code changes.

For box 1, the todo plan is durable Store state outside conversation history and is re-read into harness context for a fresh tool-enabled generation. The recorded retention proof replaces the prior conversation history and verifies the same saved item IDs and statuses are re-injected. Hull now has context compaction, but that history-replacement proof did not exercise an actual compaction round trip. The plan must remain authoritative in Store and be rehydrated after compaction; actual compaction and restart proof remains open.
