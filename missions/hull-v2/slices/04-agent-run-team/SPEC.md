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

After 03b. Depends on core-impl's Pod entity and mission/slice projection work landing first. Seats are system prompts over the same harness, not a catalog of hard-coded agent types. The lead decides what a new seat says. There is no seat-count cap. The operator in [slice 05](../05-operator/SPEC.md) is the single staffing and repair agent, not a separate HR agent plus helper.

## Observable requirements

1. **The lead manages team structure through tools.** Lead-only team tools wrap existing Runtime commands to create/rename pods, seats, missions and slices, assign seats/work, delegate, ask a lead and define a seat's system prompt. Runtime derives the calling project, seat and lead authority from trusted run context, not a claimed role/name in arguments or prompt text. Slice 05 gives the one operator the same necessary management capability through its trusted host identity. Ordinary worker seats keep their own queue/communication tools, not structural administration. Missing rename/assign/definition facades are thin extensions of the existing aggregates, never direct SQL or a second organization service.
2. **Agents coordinate through owned work.** Expose queue create, claim, handoff and block using Hull's existing task/obligation, owner fence, wake and QueueItem events. A handoff atomically closes the source obligation as handed off and creates its linked successor, preserving authored execution input and destination scope. Exact retries return the same successor; conflicts cannot strand or duplicate work. Claiming establishes one live owner, not stealing another seat's run. Blocking records a reason and continuation through existing work/wake paths. Asking a lead creates durable routed work or a decision through the existing path, not a fire-and-forget chat that loses the request.
3. **The default lead gets on with the work.** Ship the short lead prompt below as an ordinary system-prompt layer. It plans, delegates, follows up, defines purpose-built seat prompts and consults the operator about staffing without repeatedly asking the user to approve ordinary team changes. No separate HR seat is created in this slice. User requests and team results remain authored messages/work inputs, never synthesized from task titles. Prompt edits are versioned and visible; replacing a prompt does not grant tool authority or mutate an active turn's pinned instructions.
4. **Changes appear live and can be undone.** Sidebar missions, pods and seats update from the shared event/projection cursor without a reload; return briefing names the actor, change and reason. A user can ask the lead/operator to undo a team change. Undo uses receipt-backed compensating commands after checking intervening work, never deletes history or pretends to undo delivered effects. Reassignment/retirement waits for owned work to be handed off or quiescent. Conflicts explain what could not be restored. Provider/model is the only manual team-setting UI control, using 03b; no manual seat/pod/mission/slice management forms. This does not remove normal user work submission, decisions or human takeover.
5. **One architecture, no new gates.** Use the existing Runtime, Store, transcript, event cursor and one-switch autonomy with no consequence-based approval holds. There is no seat-count cap or spend cap on seats, including agent-created seats. Keep existing usage and cost reporting honest without adding a spending gate. No new crate or table is authorized. If existing aggregates/events cannot support a required operation, bring that concrete storage need to main-lead before adding a table or crate. This is implementation scope control, not an approval prompt for ordinary team work.

## Workspace-backed intent

Mission and slice specifications and team definitions should be readable in the project workspace and revision-referenced when used, so a person or resumed seat can inspect authored intent. [ADR 0002](../../../../docs/adr/0002-file-first-durability.md) keeps SQLite authoritative for operational state, receipts, ownership and events; authored files are not a second operational queue and filesystem/SQL writes are not assumed atomic. The inspected mission/slice create path currently accepts names and IDs without spec references, and seat records have a short role label. Readable, linked workspace definitions and their use in this flow remain a gap, not a shipped capability. Coordinate the file contract with the owners of Pod and mission/slice projections before implementation.

## Default lead prompt

> Own the user's outcome. Start now, split real work into clear owned queue items, delegate, and follow through until it is done. Define each seat with the system prompt its job needs, not a fixed role template. Ask the operator to assess staffing and set up additional seats when useful; there is no seat-count cap. Keep independent work moving while another item is blocked. Use atomic handoff, record blockers and evidence, and tell the user what changed and why. Do not ask permission for ordinary project work or team changes. Avoid irreversible harm outside the project and think twice before anything that cannot be undone. Respect human takeover and existing harness stops. Never invent success or hide uncertainty.

## Build seam and sources

Reuse `RuntimeCommand::{CreateSeat, CreateMission, CreateSlice, CreateWork, HandoffWork, SetObligationBlocked, CreateDecision}` and existing owner/claim/wake APIs in `crates/runtime/src/lib.rs`, `workflows.rs` and `seat_view.rs`. Reuse Store `handoff`, QueueItem events and command receipts, plus core-impl's pending pod/mission projections. Current main does not yet provide every rename, seat-definition or compensation command: add focused command/event extensions, not fictional calls to APIs that do not exist. Full prompts belong in existing authored artifact/context paths, not the 128-character `SeatRecord.role` label. Reuse `ToolRegistration` and the broker's durable admission for tools, and existing usage records for honest cost reporting. The app consumes Runtime projections only.

Learn the owned-queue and atomic close/create idea from OpenRig's `packages/daemon/src/domain/queue-repository.ts::handoffAndComplete` and `packages/daemon/src/routes/queue.ts`, inspected 2026-10-26. Borrow the idea, not code, daemon, schema, multi-host machinery or additional policy layers. Hull already has the local atomic handoff foundation.

## Proof contract

- [ ] Workspace mission, slice and team definitions are readable and their used revisions are referenced; operational state remains SQLite-authoritative, and file/SQL conflicts or interrupted writes are handled without overwriting newer authored intent.
- [ ] A real lead defines a seat prompt, manages a pod/seat and mission/slice through Runtime tools, and delegates work without manual team forms; a worker cannot acquire lead authority by changing its prompt or tool arguments.
- [ ] Queue create/claim/block and atomic handoff retain one owner and one successor through duplicate delivery, conflict and restart; the receiving seat consumes the authored input and reports a real result.
- [ ] Team changes appear live in the sidebar and return briefing; an agent-mediated undo restores a safe change or explains a conflict without erasing work/history.
- [ ] Default lead behavior and the only manual model/provider control are shown in the running app. Existing local checks, tiny real model evidence and normal review/designer workflow apply, no new gate. Operator staffing is completed by slice 05, not claimed here.
