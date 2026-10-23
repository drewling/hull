# Slice 05 W6 acceptance matrix: W2b decisions and outbox

Plan item: `05-doing-the-work/W6a` and `05-doing-the-work/W6b` (acceptance mapping only; W6 product acceptance is not claimed).

**Status:** W2b Store implementation PR #262 is merged. The W2b evidence below is a source-to-requirement map of the merged public SQLite acceptance file, not an independent QA rerun. W6a Runtime-facade and W6b native-app acceptance remain pending their respective production seams.

## Boundary and evidence basis

W2b merge candidate: PR #262 head `607b11d0accfc034d4fca5b31e82450ed2457c16`, merged as `3b506ad3640d83f4aa3154bb1eb31cb97d756d75` on 2026-10-23. The PR description reports `crates/store/tests/decision_contract.rs` at 11/11 and stable/Rust 1.88 gates passing. QA inspected the merged public test source and PR record, but did not independently execute Cargo. The prescribed Cargo flock gate is not yet available, so do not report an independent test pass from QA.

All W2b scenarios below use the public `hull_store::Store` API with a temporary on-disk SQLite database. The migration scenario uses `rusqlite` only to synthesize a prior schema version, then reopens and verifies through Store APIs. W2b does not prove Runtime continuation, UI behavior, OS notifications, or full Slice 05 acceptance.

## W2b public Store evidence map

| Store acceptance case | Public behavior observed by the test | Boundary / gap |
|---|---|---|
| `decision_create_route_answer_and_history_survive_reopen` | Creates, routes, and answers a scoped decision; verifies exact-command replay and changed-payload conflict; reads the user inbox; closes/reopens SQLite; replays the receipts and checks public decision history plus outbox rows. | Single command path, not a competing-answer race or W3b Runtime resume. |
| `decision_creation_rejects_injected_terminal_state_without_writing` | Rejects an initially Answered request and checks the public event cursor shows no partial write. | Does not exhaustively cover every malformed question/option combination. |
| `decision_creation_can_start_with_a_lead_as_current_holder` | Allows the route's initial current holder to be the project lead even when a seat is the requester; reads back the snapshot and inbox via Store. | Store contract only; no UI route rendering. |
| `duplicate_decision_id_cannot_reset_an_answered_decision` | After answer, rejects a new create using the same DecisionId and confirms snapshot and event history are unchanged. | Distinct from exact command replay, which is covered in the reopen case. |
| `schema_thirteen_migrates_additively_to_decision_snapshots` | Synthesizes the prior schema, reopens Store, creates a decision, and confirms prior events remain plus the new event. | Schema setup is a fixture; this is not a general migration fuzz test. |
| `decision_creation_rejects_foreign_project_route_holder_without_writing` | Rejects a route holder from another project and verifies no decision/event was written. | Does not cover all combinations of foreign task, scope, and seat references. |
| `resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically` | Pins task/item/queue version/owner generation, answers through Store, replays the command, and reads exactly one pending wake plus unblocked work snapshot. | Durable wake intent only; no Runtime dispatch or worker execution. |
| `resolve_block_rejects_changed_blocker_without_answer_event_or_wake` | After blocker change, rejects resolution and confirms no answer event, wake, or state transition. | One stale-blocker transition. |
| `resolve_block_rejects_changed_owner_generation_without_answer_or_wake` | Replaces the owner generation and confirms resolution does not answer, wake, or unblock work. | Store fence behavior only; no process-restart Runtime race. |
| `route_override_and_cancel_reasons_are_preserved_in_event_history` | Records user route-override and cancellation reasons, and rejects changed-payload reuse of the cancel command. | Does not test delivery/notification side effects. |
| `inbox_cursor_is_bound_to_actor_projects_and_filter_and_freezes_high_water` | Pages the public Store inbox, verifies repeat-page stability and frozen high-water, excludes later inserts, and rejects a forged or wrong-filter cursor. | Store cursor contract only; no multi-project Runtime authorization integration. |

## W6a: public Runtime acceptance still required

After W3b exposes the accepted Runtime API, add/execute the external `crates/runtime/tests/decision_inbox.rs` matrix over Runtime plus real SQLite. It must demonstrate: decision escalation from a blocked obligation; authorized inbox projection; answering the exact revision and resuming only the matching obligation once through normal F5 admission; duplicate delivery/replay after reopen without another continuation; human-control hold across restart and explicit selected handback; stale revision/occupant rejection; and foreign-project isolation. Provider/clock fakes may control boundaries only; they cannot replace Store or Runtime behavior.

**Current W6a status: blocked/pending.** W2b is merged, but the W3b Runtime integration/API is not established by the Store suite. Do not convert the Store rows above into W6a acceptance.

## W6b: native acceptance still required

After the app's inbox and notification projection lands, verify native click and keyboard answering, permission-denied behavior, generic privacy-default banners, stale-notification revalidation, foreground duplicate suppression, and that the durable inbox remains usable without OS notification permission. Capture the real app build/run and accessibility evidence.

**Current W6b status: blocked/pending.** W2b contains no app or OS-notification path. Store outbox rows are not proof of delivery or native behavior.

## QA result record and next gate

- W2b implementation and PR evidence: merged PR #262, merge SHA `3b506ad3640d83f4aa3154bb1eb31cb97d756d75`; its PR record reports the Store decision contract at 11/11.
- Independent QA Cargo result: **not run**. Core-impl reported on 2026-10-23 that the flock gate was not yet implemented and higher-priority work remained active.
- Next planned public Store command, only after the owner publishes the flock invocation and releases the QA slot: `cargo test --locked -p hull-store --test decision_contract -- --test-threads=1`.
- No remote sender, email, push service, live provider, private dataset, or native notification service was used for this matrix.
