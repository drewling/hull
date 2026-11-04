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

Decision: The operator runs in the app Runtime; headless `hull` takes the exclusive Store lock only when the app is closed, replacing two-host operation.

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
- [x] The existing Store-designated Lead is seeded as the operator role and receives operator instructions in its Run prompt. Runtime's designated-Lead test asserts the guidance is a System message, and real scratch Runtime run `01a1a60a-5819-716c-9974-1bc6625d7f29` exercised the designated operator path. `generation_admission::add_operator_instructions` inserts the guidance before the provider call. Synthetic System messages are not persisted in the transcript, so the exact real provider payload is not inspectable there. Exact provider-payload verification is Later unless a concrete failure requires it. This does not establish second-process or app-restart support.
- [ ] LATER: operator hires a seat from a reusable lead-authored seat-purpose prompt, delegates real work and reports the result. Product-partner's isolated fresh-store app run demonstrated seat creation and delegation after one initial `owner invalid` failure; the created instructions were sent as the seat's first work message, not stored as a reusable prompt. Existing inline/project-file instructions do not prove reusable prompt support. In ordinary operation the operator may decide no hire is useful and explain why, without a seat/spend cap.
- [x] One real repair. The operator completed a small repair through existing project tools in real Runtime run `01a1a60a-5819-716c-9974-1bc6625d7f29` on the approved scratch Store/project. It corrected `total.py` and added focused tests; the transcript reports 2 passed, and an independent `pytest -q` also returned 2 passed. The project and tests remain confined to scratch. Verifying this repair in the running app is Later unless a new observed failure requires it.
- [ ] OPEN: briefing shows what changed and why. The isolated fresh-store app proof showed three completed-work rows with results and evidence counts, but the titles contained raw composer text and reasons were not shown. Cost and undo guarantees are dropped; verify project isolation and user controls remain honest.

## Open follow-up

- [ ] The scratch Luna-low `hi` run emitted a `project.complete_work` call that Runtime rejected. This may be the tool-name alias issue owned by core-impl, but that has not been confirmed. Keep this separate from the app-Runtime operator work and do not fix the alias here.
