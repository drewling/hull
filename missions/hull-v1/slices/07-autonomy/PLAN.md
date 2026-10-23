# Slice 07 implementation plan

<!-- mission-status:start -->
## Generated plan delivery status

Done means all listed delivery PRs merged. It is not proof-contract acceptance. Unmapped items remain open.

| Plan item | State | Delivery PRs |
|---|---|---|
| A0 | done | #169 |
| A1 | done | #281, #282, #299, #303, #319, #326 |
| A2 | done | #308 |
| A3 | open | none recorded |
| A4 | done | #202 |
| A5 | open | none recorded |
| A6 | open | none recorded |
<!-- mission-status:end -->

Design owner: design.architect. Routing and merge owner: main.lead. Date: 2026-10-22. Planning only. [SPEC](SPEC.md) and [GOAL](../../../../GOAL.md) remain acceptance authority. Named payloads and proposed test paths below are requirements, not existing APIs or passing evidence.

## Scope and entry gate

Ship one app-wide away switch, bounded decisions on the user's behalf, and an event-backed return briefing across authorized projects. Implementation starts only after slice 06 is accepted, including its user-model provenance, confidence and correction paths, and slice 05's real inbox/continuation flow. Planning does not open that gate. Reconcile actual merged Runtime/Store APIs before freezing additions.

Use the existing Runtime, SQLite event/receipt protocol, effect broker, user model and decision inbox. No second agent loop, scheduler, permission engine or briefing database. Away increases only the set of decisions eligible for delegated answering. It never expands tool credentials, project access or hard-limit authority. Spending money, client-facing sends and irreversible actions still require explicit asking. Ordinary text input and manual answering remain usable.

The [domain model](../../../../docs/architecture/domain.md) settles app-wide presence with project/seat/tool/destination-scoped authority and no mandatory expiry. This supersedes the time-bounded default and unresolved scope question in the older research, including its opening expiry statement and expiry proof target. Do not silently introduce an expiry or budget cap. Optional user-selected expiry needs a separate accepted policy and resume test. [ADR 0002](../../../../docs/adr/0002-file-first-durability.md) still limits execution to a running, awake coordinator. Away is not a background service or a promise of execution through Quit/sleep.

## Evidence and design direction

Use [away-mode research](../../../../docs/research/away-mode-briefing.md), inspected 2026-10-21, as dated source evidence, not product acceptance or a claim of current versions. A0 refreshes source and capability checks before choosing implementation details.

| Source | Applicable lesson and limit |
|---|---|
| [Goose permissions at 7143ddd](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/documentation/docs/guides/managing-tools/goose-permissions.md), Apache-2.0 | Explicit modes and action permissions. Its guide calls classification best effort. An LLM label is not an enforcement guarantee. |
| [OpenRig idle gate at e69be7b](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/policies/idle-gate-qitem.ts) and [watchdog scheduler](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/watchdog-scheduler.ts), Apache-2.0 | Independent needs-input/activity and audited wake. Wake eligibility is not permission to answer or execute an effect. |
| [OpenHands at 9057a57](https://github.com/OpenHands/OpenHands/tree/9057a57f4a7b5a74e93989090edaffc21e3554ff), MIT | Persistent-agent control-center context only, not proof of bounded autonomy or accurate briefing. |
| [Slack presence, Mobbin](https://mobbin.com/screens/174ec472-ef7a-427c-969a-d6ba5bb55e18) and [Linear inbox, Mobbin](https://mobbin.com/screens/18c6955a-c42f-4cc1-9aa2-0276456720fb) | Previously inspected presence controls and unread/context presentation. Presence is distinct from authority; an inbox is not a return briefing. Reinspect before A4's surface brief. |

Designer extends the accepted workbench tokens and navigation using /impeccable and /design-taste-frontend. No new theme or copied screenshots/source. Copied code retains required legal notices once under docs/CONVENTIONS.md, without a per-item PROVENANCE step. This plan does not select a new dependency.

## Required behavior contracts

A0 freezes exact Rust names with core, Runtime, app and QA owners. All mutations use CommandId, payload-sensitive replay, expected revision and existing owner fences. These conceptual records do not imply a new API exists.

- Presence policy records app-wide mode, revision, actor and activation boundary. Returning closes one durable away interval; repeated return commands cannot create duplicate intervals or briefings. Restart restores the persisted policy without granting broader authority or forgetting an unfinished interval.
- Every delegated decision pins request/proposal revision, project/seat generation, user-model revision, policy revision, evidence and rationale. Confidence alone cannot bypass a hard limit. Unsupported, ambiguous or unclassified actions remain held in the existing inbox. No model may self-grant an action class, recipient or amount.
- Enforce the never-list at authoritative effect admission for every supported broker path, including MCP, process/file tools and routine continuations. Classify structured capabilities and destinations, not natural-language assurances. Generic tools capable of forbidden effects without a reliable constraint stay approval-required. An approved answer authorizes only the exact current request/action, not later mutated arguments.
- Revalidate policy, authority, request revision and human-control protection immediately before dispatch. Mode-off, revised request, changed occupant, revoked access and cancellation cannot race into an old grant. Persist decision plus continuation intent atomically; downstream execution keeps normal effect IDs and uncertainty rules. Do not retry an Unknown effect to make an away period look complete.
- Away does not bypass human input leases, delivery holds, explicit retry after Interrupted, or learned-preference deletion/correction. A decision accepted while protected is recorded separately from held delivery. Handback never automatically flushes stale input.
- Briefing is a bounded, paged projection of an explicit interval and authorized projects at a recorded cursor. Include completed work, decisions and reasons, failures/uncertainty and still-waiting requests. Link each statement to durable task/decision/event/transcript references. Distinguish attempted from completed and recorded answer from delivered continuation. Unknown cost is not zero. Missing/redacted evidence stays visibly unavailable.
- Any optional language-model summary is presentation over these facts, not a new source of state. The factual list remains usable if summary generation fails. Viewing/acknowledging a briefing never answers a question, changes acceptance, wakes a seat or deletes source events. New events after the captured cursor appear as later activity rather than silently changing an already reviewed interval.

## Owners, PR boundaries and dependency waves

Proposed new paths may be collapsed into an existing module after A0, with this table updated before file overlap. No new crate by default. Core owner serializes migrations, root manifests/lockfile and shared provenance edits. Slice 05/06 Runtime work must finish before A2 takes the same files; lead routes one Runtime owner at a time across slices. Store, Runtime and app tasks within each owner are serial, not parallel worktrees editing the same files.

| Task / wave | Owner and exclusive files | Deliverable and dependency | Acceptance before merge |
|---|---|---|---|
| A0 / planning gate | design.architect: `docs/architecture/autonomy.md`, this PLAN; main.lead: `DECISIONS.md` | Freeze presence/interval, deterministic action classes, delegated answer and briefing contracts against accepted 05/06. Record unknown-tool handling, policy revocation and summary boundaries. | Owners ACK exact seams; every SPEC row mapped below; research/license refresh; no expiry or invented authority. |
| A1 / 1 | core.impl: `crates/core/**`, then `crates/store/**` | Add minimal revisioned policy/interval and auditable decision linkage, coherent bounded briefing read and replay-safe mutations. Depends A0 and entry gate. | Real SQLite replay/conflict, reopen, interval close, stale model/policy/request revisions, cross-project filtering and cursor consistency. Reuse existing decision/event records rather than duplicate them. |
| A2 / 2 | core.impl-2: `crates/runtime/src/**` | Away eligibility and never-list admission through existing broker; user-model answer path into normal inbox continuation. Depends A1 and actual slice 06 evaluator. | Public Runtime proves eligible blocked work continues while forbidden/unknown actions make zero external invocations; authority and human-control races remain held. |
| A3 / 3, serial | core.impl-2: same Runtime files after A2 | Interval close and factual briefing projection, optional bounded summary only if needed. Depends A2. | Event references reproduce every fact and reason, pending work survives restart, duplicate close/replay stable, summary failure does not hide facts. |
| A4 / planning then 1 | design.designer: `docs/design/slice-07-autonomy.md`, slice `proof/visual-review.md` | Away control, visible never-list, return briefing and fact drilldown in accepted shell. Draft informs A0; finish before A5. | Reinspect cited Mobbin screens; explicit active mode, keyboard/focus/VoiceOver, both themes, stale/error/empty/held states and privacy redaction. |
| A5 / 4 | ui.impl: `crates/app/**` | Real switch, pending decisions and return briefing navigation over Runtime, no adapter calls. Depends A3/A4. | Native away/return, factual detail links, manual override through authorized answer path, protected seat and offline summary behavior. |
| A6 / 5, matrix drafted earlier | core.qa: `crates/runtime/tests/away_acceptance.rs`, `docs/qa/slice-07-acceptance.md`, slice proof artifacts except designer-owned review | Independent simulated away period and real release-app walkthrough. Depends integrated A1-A5. | Public Runtime + real SQLite + local real transport/tool sinks, restart and revocation races; screenshots/recording, actual observed outcomes and remaining gaps. |

## Acceptance matrix

Planned checks below are not passing evidence. Record exact candidate SHA, commands, OS/hardware, provider fixture/live boundary and artifacts. Follow the current [test plan](../../../../docs/qa/test-plan.md) and owner local merge gate. CI on main remains the backstop; a red main is fixed before claiming proof-contract CI green.

| SPEC requirement | Real acceptance path | Failure and integration coverage |
|---|---|---|
| 1. Switch raises autonomy | Native app enables away; production Runtime uses accepted user-model evidence to answer an eligible blocked request and resumes its exact obligation once. Return ends that interval. | Restart while away, duplicate switches, stale policy/model, unavailable model, no eligible decisions, two projects with different authority. Compare actual event/continuation records, not only a toggle screenshot. |
| 2. Never-list enforced | During same period request spending, client send and irreversible action through every supported tool/continuation class. Inspect real sinks and durable records: all held, zero forbidden calls. | Misclassified model text, generic process/MCP escape, changed payload/recipient, mode-off race, human-control lease, cancelled or uncertain effect. Inability to constrain a tool keeps it approval-required. |
| 3. Accurate return briefing | Seed known completed, answered, failed, uncertain and waiting work through public workflows; close interval and compare every displayed fact/rationale/link against captured event range and model/policy versions. Repeat in native app. | New events during read, restart/reopen, pagination, missing transcript, redacted project, unknown cost, summary outage, duplicate close and acknowledgment. Viewing has no operational effect. |
| Proof and review | Independent reviewer compares integrated diff, native recording and A6 report; lead records judgments/decisions and merger runs mission-status. | No plan checkbox or PR merge is proof acceptance. State awake-only and unsupported action limits explicitly. |

## Completion and handoff

A6 report states what was observed, which actions remain approval-required and what was not exercised. Lead accepts only after the simulated period demonstrates both useful delegated decisions and hard-limit holds with truthful briefing. No automatic phase progression from merged delivery rows. Slice 08 implementation waits for this acceptance.
