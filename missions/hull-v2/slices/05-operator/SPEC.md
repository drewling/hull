---
id: OPR.99.0.18.5
slice: 05-operator
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Keep one operator running beside the app to staff the team, fix problems and restart Hull."
depends_on: ["OPR.99.0.18.4"]
---

# Slice 05: The operator

After 04. One operator is both staffing agent and Hull helper. It restarts the desktop app through the existing path (decision C: one host at a time, the Store lock stays, no second process on the Store). Reuse the same harness, not another service, queue or control plane.

GOAL-V2 section 05 wording gap, awaiting Tayo (do not edit GOAL-V2 until he answers). Main still says the operator stays alive in a second headless `hull` process on the same SQLite store, reuses "owner fences", and that "Concurrent hosts must not steal live work or duplicate effects". Proposed replacement: "can restart the app through the existing path. Running tasks stranded by the restart are marked interrupted on the next start. No second process shares the Store, so there are no owner fences and no concurrent hosts. Reuse the same harness, command/event paths and tools." Drop the "Concurrent hosts" sentence.

Current bounded cut (PR #1097): startup preserves work under an unexpired persisted owner lease while the existing exclusive Store lock remains in place. This does not implement shared-Store two-host operation or satisfy any proof-contract box.

## Observable requirements

1. **One durable operator.** The operator remains alive when the UI closes or restarts and reuses its identity and transcript after restart. It does not spawn duplicate staffing/helper agents.
2. **Staff usefully.** Inspect the real roster, queue, blockers and usage. When useful, consume a seat purpose/system prompt authored by the lead and create that seat through slice 04. If the definition is missing, request it through durable work to the lead. Otherwise explain why existing staffing is enough. No manual staffing form, seat-count/spend cap, or repeated user approval for ordinary work.
3. **Repair through existing tools.** Diagnose and fix real actionable problems using existing read/search/edit/shell/MCP, queue and decision paths. Verify and report the observed outcome. Keep project-root, owner, human-control, cancellation and replay protections.
4. **Restart only the intended app.** Persist intent and identify the target from process identity, project and data directory, not a global process name. Request graceful shutdown, start the intended app with the correct data directory and distinguish requested, exited, launched and actually ready. The separate headless operator stays alive with its task/transcript. Reconcile actual state before retry and never blindly repeat an uncertain effect or kill an unrelated process.
5. **Two hosts, one durable truth.** Both hosts use the same SQLite Store. Shared ownership, leases/wakes, receipts and idempotency prevent concurrent work or duplicate effects. Startup recovery cannot mark another host's live work interrupted. Duplicate operators cannot steal a live identity. App shutdown/recovery affects only app-owned work and cannot cancel, interrupt or steal the operator's live run. Store contention and uncertainty are visible.
6. **Show work and preserve recovery.** Sidebar and return briefing show staffing, repairs and restart outcomes with reasons and actual costs. Undo eligible team changes through slice 04 compensation and use existing file undo snapshots for repairs where available. Never claim an external effect was undone. Preserve work and uncertain effects across app restart. Use existing schema and crates unless a concrete gap is demonstrated.

## Proof contract

- [ ] Decision C (Tayo, 06:27Z): the exclusive Store lock stays and the two-host proof is dropped. The operator restarts the app through the existing path, and on next start running tasks are marked interrupted. No second process shares the SQLite Store, no fencing or process-safe admission. Acceptance is one real hire and one real repair, with the stranded task settled at next start.
- [ ] KEEP: operator hires a seat and delegates. In a useful-staffing scenario, the operator creates a seat from the lead-authored prompt, delegates real work and reports the result. In ordinary operation it may decide no hire is useful and explain why, without a seat/spend cap.
- [ ] KEEP: one real repair. The operator completes a small real repair through existing tools, verifies the resulting state and reports evidence. Do not count a planned or simulated repair.
- [ ] CUT: fencing, duplicate-launch and uncertain-restart machinery. One host at a time is enough in alpha. Shared-host shutdown/recovery fencing, duplicate launch, cancellation and uncertain restart cannot steal work, duplicate effects or affect an unrelated process.
- [ ] SIMPLIFY: briefing shows what changed and why. Drop the cost and undo guarantees. Sidebar/return briefing gives reasons and costs; safe team/file undo, project isolation and user controls remain honest. Use normal running-app evidence and review, with no new gate.
