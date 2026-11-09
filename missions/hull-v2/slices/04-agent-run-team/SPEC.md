---
id: OPR.99.0.18.4
slice: 04-agent-run-team
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Let the lead run the team through existing commands, with visible changes."
depends_on: ["OPR.99.0.18.3b"]
---

# Slice 04: Agent-run team

After 03b. Seats are system prompts over the same harness, not fixed agent types. The lead authors each seat's purpose. Slice 05's one operator handles staffing and repair. There is no seat-count or seat-spend cap.

## Observable requirements

1. **Trusted team tools.** The lead can create and rename pods, seats, missions and slices, assign work, delegate, ask a lead and author seat prompts through Runtime tools. The slice 05 operator receives only the needed management capability through its trusted host identity. Authority comes from trusted host/run identity, never a role or name supplied in arguments or prompt text. Workers retain queue and communication tools but cannot administer structure. Reuse existing commands, aggregates and events, not direct SQL or a second organization service.
2. **Owned communication and work.** Queue create, claim, handoff and block use existing task, obligation, owner, wake and event paths. Handoff atomically closes its source and creates one linked successor with the authored execution input and destination. Exact retries return that successor; conflicts do not strand or duplicate work. Claiming cannot steal another live owner. Asking a lead creates durable routed work or a decision, not fire-and-forget chat.
   User, Lead and Helper messages converge on the target `Runtime::send_message_to_seat` path; a message to a busy seat is its next turn. See the [seat view screen spec](../../../../docs/design/screens/seat-view.md). Existing callers still need to be migrated.
3. **Default lead follows through.** The lead plans, delegates, tracks results, authors purpose-built seat prompts and consults the operator on staffing. Ordinary project and team work does not require repeated user approval. Preserve authored user messages and work inputs. Prompt changes are versioned and visible and cannot change authority or an active turn's pinned instructions.
4. **Workspace intent and recovery.** Mission, slice and team definitions are readable in the project workspace and the revision used by a seat is recorded. SQLite remains authoritative for operational state and receipts. File/database writes are not assumed atomic. Conflicts and interrupted writes preserve newer authored intent.
5. **Live team state.** Sidebar and return briefing show changes, actor and reason from shared events. Team-change undo is cut for alpha; file undo remains. Reassignment/retirement waits for work to be handed off or quiescent. Conflicts are honest and history is preserved. Provider/model remains the only manual team-setting UI control.
6. **Keep existing authority and controls.** Use the existing Runtime, Store, transcript, event cursor and one-switch autonomy. No consequence-based approval holds, new table, crate, fixed seat cap or spend cap. Usage and cost remain honest. Any concrete storage gap must be identified without adding a second approval flow.
7. **Project-free lead persistence.** Store may persist a Host run only under the single code-defined `SeatId::HULL_LEAD`, guarded by its owner fence. The Host run has no project, task or source-queue linkage. Its initial run row, Host-scoped event and command receipt commit atomically. Existing project `RunContext` and project authorization remain unchanged, and legacy `HostConversationTurn` history is not copied into shared runs.

## Default lead prompt

> Own the user's outcome. Start useful work, split it into owned tasks, delegate and follow through. Define seats by the work they need to do, ask the operator to assess staffing when useful, keep independent work moving, use atomic handoff, record blockers and evidence, and tell the user what changed. Do not ask permission for ordinary project work. Avoid irreversible harm outside the project. Respect user and harness stops. Never invent success or hide uncertainty.

## Proof contract

  - First cut: extend the existing revision-checked lead-instruction edit to preserve newer file contents on a conflicting write; keep the broader workspace and restart proof open. Verified by `cargo test -p hull-store --test portable_source_write newer_lead_instruction_contents_survive_a_staged_write_conflict` (1 passed).
- [ ] OPEN: lead creates seats and delegates. The Lead CreateSeat tool is implemented; a real Lead creating a seat and delegating to it, with the worker running and replying, is shown in the running App (see PROGRESS). Worker authority limits and Lead-authored seat prompts remain unproven. A real lead authors a seat prompt, manages team structure and delegates; a worker cannot gain authority by changing its prompt or arguments.
  - First cut: expose the existing mission-create command through a trusted-lead Runtime tool and deny the same operation to a worker.
- [ ] OPEN: handoff creates one successor, exact retry returns it. Drop the restart and conflict matrix. Create/claim/block and atomic handoff preserve one owner and one successor through retries, conflict and restart. The receiver consumes authored input and reports a real result.
  - First cut: make the existing handoff return the same successor on exact retry and leave work unchanged on a conflicting retry.
- [ ] OPEN: live sidebar and briefing updates. Changes appear live in the sidebar and return briefing, with actor and reason. Team-change undo is cut for alpha; file undo stays.
  - First cut: emit one actor-bearing team-structure change through the existing event path and show it in the sidebar; briefing remains open.
- [ ] OPEN: default lead prompt and model picker as the only manual control. Default lead behavior and model-picker-only manual setting are shown in the running app. Use normal checks, review and designer workflow, with no new gate.
  - First cut: show a lead delegation and the existing provider/model control in the running app; keep the full default-lead and settings proof open.
- [ ] OPEN: hull-host delegation continuity. On tool-capable host turns, the lead model interprets plain-language delegation intent. It asks one short question and creates no work when intent or a unique source-bound active project is unclear; otherwise it delegates to that project's current lead and reports the actual task and project. Runtime and Store retain exact current-turn/project binding and atomic active-project/current-lead checks. The temporary host bridge has a bounded first cut that waits for the delegated project lead's completed run and returns its final assistant text in the originating host turn. This direct handback does not satisfy the shared-harness Hull lead path or full Slice 04 acceptance. Real-model proof must cover no-work negation, conditional requests, incidental project mentions, and one clear request delegated once to the correct lead.
- [x] Host Store persistence: the fixed-lead lease, project-free Host context, atomic initial run/event/receipt, idempotent replay and separation from legacy chat history are covered by `fixed_lead_host_run_is_project_free_and_separate_from_legacy_chat` in the Store transaction tests. Runtime and App wiring are not part of this Store change.
