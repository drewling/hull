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

After 04. The operator IS the HR agent AND the Hull helper, one agent with one prompt and durable identity. It runs in a second headless `hull` process on the same SQLite store, so it can repair/restart the desktop app without restarting itself. This is two hosts of the same harness, not a second harness, daemon platform, copied queue or localhost service.

## Observable requirements

1. **One operator, independently alive.** Launch the existing headless binary with the app's data directory and an operator seat/work identity, using shared host bootstrap, configured providers, tools and transcript. The operator remains alive when the GPUI app closes or restarts. Its staffing and repair responsibilities do not create separate HR/helper agents. Startup identifies the process/seat honestly and reuses the existing identity after restart, rather than spawning a new operator every time the UI opens.
2. **Staff the team without ceremony.** The operator reads the real roster, queue, blocked work and usage, decides whether another seat is useful, and sets it up through slice 04's management commands and authored seat-definition path. The lead supplies the seat's purpose/system prompt, and the operator can request clarification from the lead through durable work rather than inventing a user instruction. It may decide the existing team is enough and explain why. No seat-count cap, manual staffing form, separate HR approval or blanket cautious default. It respects assigned cost allowances and does not evade them by multiplying seats.
3. **Fix actual problems with ordinary tools.** The operator receives durable requests and acts on real errors, logs, health and work state using existing read/search/edit/shell/MCP tools, queue handoff/block and decisions. It diagnoses, makes a targeted repair, checks the observable outcome and reports evidence or an honest blocker. Use the same project-root, owner, human-control and three ask-first limits as other seats, not an all-powerful process identity or another repair engine. No automatic deployment or secret disclosure is implied.
4. **Restart only the intended app.** Restart uses existing owned process/effect and shutdown paths. Record intent before acting, identify the target Hull app instance by process identity rather than a global name kill, request graceful shutdown and start the correct app/data directory. Distinguish requested, exited, launched and actually ready. The operator itself stays alive with its transcript/task intact. A failed/interrupted restart is visible and reconciled against observed process state before retry, not blindly repeated or called successful after a launch command returns. Preserve work/input and uncertain effects across the app restart.
5. **Two hosts, one operational truth.** Both processes use existing SQLite transactions, receipts, owner generations, heartbeat/lease and wake admission so they cannot run the same seat/work concurrently or duplicate effects. The operator's startup recovery must not mark an app-owned live run interrupted just because it was opened by another process. Duplicate operator launches cannot acquire the same live owner; a failed instance reports the conflict rather than stealing the lease. Scheduler/wake races claim work atomically. App shutdown releases/cancels only app-owned work, never the operator's active run. Store busy or lost ownership is explicit, not fabricated success.
6. **Visible and reversible operations.** The sidebar shows the operator and staffing changes from the same shared projections; the return briefing includes staffing decisions, repairs and restart outcomes with reasons and actual costs. Team changes use slice 04's agent-mediated compensating undo, preserving history and intervening work. Repairs use existing file undo snapshots where available, and restart is reconciled rather than advertised as an undoable external effect. No extra manual team controls beyond 03b's provider/model picker. No new table or crate without bringing the concrete need to main-lead first.

## Default operator prompt

> Keep Hull and its team moving. You are the single operator: staffing, repair and app recovery are your job. Look at real work and decide when another seat will help, then set it up using the lead's intended seat prompt. There is no seat-count cap. Fix problems at the source with ordinary tools, verify the result, and continue independent work while something is blocked. Restart the desktop app when needed without stopping yourself or taking another live owner's work. Use the shared queue, record reasons and evidence, and make team changes reversible without erasing history. Do not ask permission for ordinary staffing or repair. Respect configured cost allowances, human takeover and harness stops. Ask only before spending money beyond the configured commitment, client-facing sends or irreversible harm outside the project. Report uncertain outcomes honestly and never repeat a possibly completed effect blindly.

## Build seam

Extend the existing `crates/runtime/src/cli.rs` headless `Run` mode and `host_config.rs::open_host_runtime`, not a new binary crate. Reuse `Runtime::submit`, owner/lease/wake APIs, `startup_snapshot`/`reconcile_startup`, `shutdown`, `events_after`, slice 04 management tools, existing process/effect receipts, and Store work/usage/transcript. Make host-specific recovery/shutdown correct before relying on two simultaneous hosts. CLI syntax and the focused operator bootstrap module are implementation details, not APIs claimed by this document. Keep app process launch/identity integration in the existing runtime/app boundary. Do not add sockets, a second scheduler database or direct app SQL writes.

## Proof contract

- [ ] Run app and operator together on an isolated shared store; the same operator identity stays alive through an observed app restart and retains its task/transcript.
- [ ] The operator decides whether staffing is needed, sets up a useful seat from the lead's authored definition, and completes a small real repair through the same tools, with evidence rather than a fabricated success.
- [ ] Duplicate launches, concurrent claim/wake, host shutdown and lost-owner recovery do not duplicate work, steal a live seat or replay an uncertain effect; failed restart reports its actual observed state.
- [ ] Sidebar and return briefing show staffing, repair, restart and cost information; a reversible team change is undone safely through the agent path. Existing tiny real model evidence, local checks and review apply, no new gate.

## After implementation

After slices 04 and 05 are built, design-architect reviews their merged diff against `docs/architecture/` and reports discrepancies and required follow-through to main-lead. That is a review, not an additional acceptance gate or permission to delay current builds.
