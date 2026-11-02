---
id: OPR.99.0.18.4
slice: 04-agent-run-team
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Let the lead run the team through existing commands, with visible, reversible changes."
depends_on: ["OPR.99.0.18.3b"]
---

# Slice 04: Agent-run team

After 03b. Seats are system prompts over the same harness, not fixed agent types. The lead authors each seat's purpose. Slice 05's one operator handles staffing and repair. There is no seat-count or seat-spend cap.

## Observable requirements

1. **Trusted team tools.** The lead can create and rename pods, seats, missions and slices, assign work, delegate, ask a lead and author seat prompts through Runtime tools. The slice 05 operator receives only the needed management capability through its trusted host identity. Authority comes from trusted host/run identity, never a role or name supplied in arguments or prompt text. Workers retain queue and communication tools but cannot administer structure. Reuse existing commands, aggregates and events, not direct SQL or a second organization service.
2. **Owned communication and work.** Queue create, claim, handoff and block use existing task, obligation, owner, wake and event paths. Handoff atomically closes its source and creates one linked successor with the authored execution input and destination. Exact retries return that successor; conflicts do not strand or duplicate work. Claiming cannot steal another live owner. Asking a lead creates durable routed work or a decision, not fire-and-forget chat.
3. **Default lead follows through.** The lead plans, delegates, tracks results, authors purpose-built seat prompts and consults the operator on staffing. Ordinary project and team work does not require repeated user approval. Preserve authored user messages and work inputs. Prompt changes are versioned and visible and cannot change authority or an active turn's pinned instructions.
4. **Workspace intent and recovery.** Mission, slice and team definitions are readable in the project workspace and the revision used by a seat is recorded. SQLite remains authoritative for operational state and receipts. File/database writes are not assumed atomic. Conflicts and interrupted writes preserve newer authored intent.
5. **Live, reversible team state.** Sidebar and return briefing show changes, actor and reason from shared events. Agent-mediated undo uses receipt-backed compensation after checking intervening work. Reassignment/retirement waits for work to be handed off or quiescent. Conflicts are honest and history is preserved. Provider/model remains the only manual team-setting UI control.
6. **Keep existing authority and controls.** Use the existing Runtime, Store, transcript, event cursor and one-switch autonomy. No consequence-based approval holds, new table, crate, fixed seat cap or spend cap. Usage and cost remain honest. Any concrete storage gap must be identified without adding a second approval flow.

## Default lead prompt

> Own the user's outcome. Start useful work, split it into owned tasks, delegate and follow through. Define seats by the work they need to do, ask the operator to assess staffing when useful, keep independent work moving, use atomic handoff, record blockers and evidence, and tell the user what changed. Do not ask permission for ordinary project work. Avoid irreversible harm outside the project. Respect human takeover and harness stops. Never invent success or hide uncertainty.

## Proof contract

- [ ] Workspace definitions and used revisions survive conflicts/interrupted writes without overwriting newer intent.
  - First cut: extend the existing revision-checked lead-instruction edit to preserve newer file contents on a conflicting write; keep the broader workspace and restart proof open.
- [ ] A real lead authors a seat prompt, manages team structure and delegates; a worker cannot gain authority by changing its prompt or arguments.
  - First cut: let a trusted lead create one project mission through the existing command, while a worker is denied the same operation.
- [ ] Create/claim/block and atomic handoff preserve one owner and one successor through retries, conflict and restart. The receiver consumes authored input and reports a real result.
  - First cut: add one atomic handoff using the existing owner and wake paths, with exact retry returning the same successor and conflicting retry changing nothing.
- [ ] Changes appear live in the sidebar and briefing. Undo restores a safe change or explains conflict without erasing work/history.
  - First cut: show one team-structure change and its actor in the sidebar from the existing event stream, without claiming briefing or undo proof.
- [ ] Default lead behavior and model-picker-only manual setting are shown in the running app. Use normal checks, review and designer workflow, with no new gate.
  - First cut: show a lead delegation and the existing provider/model control in the running app; keep the full default-lead and settings proof open.
