# Slice 05 W6 acceptance matrix: W2b decision and outbox

Plan item: `05-doing-the-work/W6a` and `05-doing-the-work/W6b` (acceptance mapping only; W6 product acceptance is not claimed).

**Status:** W2b Store implementation PR #262 is merged. The evidence map below records the merged public SQLite tests and reported PR results. QA did not independently rerun Cargo for this document. W6a Runtime-facade and W6b native-app acceptance remain pending their production seams.

## Boundary and evidence basis

W2b merge candidate: PR #262 head `607b11d0accfc034d4fca5b31e82450ed2457c16`, merged as `3b506ad3640d83f4aa3154bb1eb31cb97d756d75` on 2026-10-23. Its PR record reports `crates/store/tests/decision_contract.rs` at 11/11 and stable/Rust 1.88 gates passing. QA inspected the merged public test source and PR record, but did not independently execute Cargo. The repository now provides `docs/scripts/cargo-gate`; this document change does not invoke it.

The W2b scenarios use public `hull_store::Store` operations with on-disk SQLite. The migration scenario synthesizes a prior schema, then reopens and verifies through Store APIs. W2b evidence does not prove Runtime continuation, UI behavior, OS notifications, or complete Slice 05 acceptance.

## W2b public Store evidence map

| Merged Store test | Behavior represented by the test source | Boundary / gap |
|---|---|---|
| `decision_create_route_answer_and_history_survive_reopen` | Creates, routes, and answers a scoped decision; checks exact-command replay and changed-payload conflict; reads the user inbox; reopens SQLite; replays receipts and checks public decision history and outbox rows. | One command path, not a competing-answer race or W3b Runtime resume. |
| `decision_creation_rejects_injected_terminal_state_without_writing` | Rejects an initially Answered request and checks that the public event cursor shows no partial write. | Not exhaustive malformed question/option validation. |
| `decision_creation_can_start_with_a_lead_as_current_holder` | Allows the initial route holder to be the project lead when a seat is the requester; reads back snapshot and inbox through Store. | No UI route rendering. |
| `duplicate_decision_id_cannot_reset_an_answered_decision` | Rejects a new create using the same DecisionId after answer and confirms snapshot/event history are unchanged. | Distinct from exact-command replay. |
| `schema_thirteen_migrates_additively_to_decision_snapshots` | Synthesizes the prior schema, reopens Store, creates a decision, and confirms prior events remain with the new event. | Fixture migration case, not general migration fuzzing. |
| `decision_creation_rejects_foreign_project_route_holder_without_writing` | Rejects a route holder from another project and verifies no decision/event write. | Not every foreign task, scope, and seat combination. |
| `resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically` | Pins task/item/queue version/owner generation, answers through Store, replays the command, and reads one pending wake plus unblocked work snapshot. | Durable wake intent only, not Runtime dispatch or worker execution. |
| `resolve_block_rejects_changed_blocker_without_answer_event_or_wake` | Rejects resolution after blocker change and confirms no answer event, wake, or state transition. | One stale-blocker transition. |
| `resolve_block_rejects_changed_owner_generation_without_answer_or_wake` | Replaces owner generation and confirms resolution does not answer, wake, or unblock work. | Store fence only, not a process-restart Runtime race. |
| `route_override_and_cancel_reasons_are_preserved_in_event_history` | Records user route-override and cancellation reasons and rejects changed-payload reuse of the cancel command. | No delivery/notification side effects. |
| `inbox_cursor_is_bound_to_actor_projects_and_filter_and_freezes_high_water` | Pages the public Store inbox, checks repeat-page stability and frozen high-water, excludes later inserts, and rejects forged or wrong-filter cursor. | Store cursor only, not multi-project Runtime authorization integration. |

## Supplemental W2b coverage matrix

These are explicit acceptance requirements and gaps mapped against the merged test names above. “Partial” or “not represented” is not a failure result. No additional test was run for this matrix.

| ID | Requirement and intended public observation | Existing coverage / remaining gap |
|---|---|---|
| D1 Create, route, scope, and validate | Create a project-scoped decision with origin, requester/generation, route hops, holder, blocked-work context, typed question/options, and optional proposal. Read public snapshot/history and verify stable ID, revision progression, attribution, origin, and scope. Invalid fields or foreign references must leave no partial request, event, receipt, or outbox item. | Partial: create/route/history/reopen and foreign-project holder cases exist. Exhaustive malformed fields and foreign task/seat combinations are not represented by the named cases. |
| D2 Answer at current revision with typed authority | Answer using current decision revision, current holder actor, selected option, matching typed payload, and command ID. Verify durable answer/actor/option/payload/event/receipt. Reject stale revision, wrong holder/actor, invalid option, response-kind/constraint mismatch, stale proposal, or scope mismatch without task mutation or continuation. Free text must not alter pinned action arguments or grant tool authority. | Partial: answer/history/replay is represented, but the merged source map does not establish all typed constraint, actor, and proposal rejection branches. |
| D3 Competing answers | Submit two valid commands against the same open revision. Exactly one answer wins durably. The loser sees the authoritative revision/answered conflict, with receipts and reopened state consistent. | Not represented by the listed merged tests. |
| D4 Answer and continuation atomicity | For a blocked-work answer, verify answer, event, receipt, and exactly one matching wake/outbox intent commit together. Inject transaction failure and verify neither answer nor intent remains, then retry once. | Partial: the successful resolve-block path asserts one wake atomically. A transaction-failure injection case is not represented in the listed tests. |
| D5 Replay and payload conflict | Replay an identical command before and after SQLite reopen and receive the original receipt without duplicate answer/event/wake. Reuse the command ID with a changed canonical payload and require conflict without mutation. | Represented for the create/route/answer reopen case as described above. |
| D6 Answer, delivery, and acceptance are distinct | Read supported delivery/outbox state transitions. Duplicate acknowledgement is idempotent. A queued answer is not proof of delivery and is not task acceptance. Human-control holds survive reopen and handback does not silently flush them. | Partial: a pending durable wake is observed. Delivery acknowledgement, held-delivery lifecycle, and selected handback are not established by the listed Store tests. |
| D7 Outbox scope, ordering, and privacy | Read bounded pending items through public Store queries. Check stable IDs/revisions/project, deterministic ordering/cursor/filtering, retry identity, and absence of secret or sensitive message content. Never exercise remote transport in W2b. | Partial: inbox cursor binding/high-water and outbox rows are observed. A complete payload-minimization assertion and delivery retry are not represented by the listed test map. |
| D8 Revision supersession | Revise/reroute an open decision and preserve ordered history. A prior holder, stale response, or superseded proposal cannot answer the new revision. | Not represented by a dedicated case in the listed merged tests. |

## W6a: public Runtime acceptance still required

After W3b exposes its accepted Runtime API, add/execute `crates/runtime/tests/decision_inbox.rs` over public Runtime plus real SQLite. Demonstrate escalation from a blocked obligation, authorized inbox projection, answering the exact revision, and resuming only the matching obligation once through normal F5 admission. Check duplicate delivery/replay after reopen, human-control hold across restart and explicit selected handback, stale revision/occupant rejection, and foreign-project isolation. Provider/clock fakes may control boundaries only. They cannot replace Store or Runtime behavior.

**Current W6a status: blocked/pending.** W2b is merged, but W3b Runtime integration/API is not established by Store tests. Do not convert W2b rows into W6a acceptance.

## W6b: native acceptance still required

After the app's inbox and notification projection lands, verify native click and keyboard answering, permission-denied behavior, generic privacy-default banners, stale-notification revalidation, foreground duplicate suppression, and that the durable inbox remains usable without OS notification permission. Capture real app build/run and accessibility evidence.

**Current W6b status: blocked/pending.** W2b has no app or OS-notification path. Store outbox rows are not proof of delivery or native behavior.

## QA result record

- W2b implementation and PR evidence: merged PR #262, merge SHA `3b506ad3640d83f4aa3154bb1eb31cb97d756d75`; its PR record reports the Store decision contract at 11/11.
- Independent QA Cargo result: **not run**. The 11/11 result above is the PR-reported result, not a QA rerun.
- This document records a source-to-requirement map and supplemental gaps. It does not claim that unrepresented D1-D8 branches were executed or passed.
- No remote sender, email, push service, live provider, private dataset, or native notification service was used for this matrix.
