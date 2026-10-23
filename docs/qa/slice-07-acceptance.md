# Slice 07 simulated away-period QA mechanics

Plan item: `07-autonomy/A6`.

## Evidence boundary

`crates/runtime/tests/away_acceptance.rs` is an in-memory synthetic simulator only. It does not call production Runtime/Store, enforce an effect broker, persist SQLite rows, execute a real transport/tool sink, exercise process restart, or prove native release behavior. Slice 07 APIs are not present in the inspected source. These tests check that the planned safety cases are represented in a deterministic fixture; they are not A6 acceptance and must not be used to claim away mode works.

## Requirement-to-check map

| Requirement | Synthetic check | Limitation before production APIs |
|---|---|---|
| Away eligibility remains scoped to project and allowed tools | `away_scope_and_never_list_allow_only_synthetic_bounded_read` permits one synthetic bounded read and rejects another project/tool | Does not test authoritative dispatch or real credentials. |
| Never-list and unknown actions remain held | Same test rejects unknown, spending, client send, irreversible action, and credential change | Fixture classifier is hard-coded; no product classifier or sink invocation is involved. |
| Return, cancellation, and policy revocation fence stale eligibility | `mode_off_cancellation_and_policy_revision_change_reject_stale_eligibility` verifies all three fixture conditions reject | No concurrent transaction/race, persisted revision, occupant generation, or Runtime admission path is exercised. |
| Briefing is bounded to captured cursor, keeps uncertainty and source references | `return_briefing_is_bounded_to_the_captured_cursor_and_preserves_outcomes` retains references and `completed`/`unknown` outcomes, excludes later cursor, and checks page limit | No SQLite projection/reopen or actual source-event linkage is tested. |
| Interval closure is idempotent and cursor-bounded | `simulated_return_closes_one_interval_and_replay_does_not_move_its_cursor` rejects a cursor before start and a second return that would move the end cursor | Still in-memory only; no durable interval receipt/reopen. |
| Replayed command has no duplicate effect | `synthetic_command_replay_has_one_effect_and_unauthorized_command_has_none` models a command-ID set and counter | Counter is not an external effect broker or durable receipt. |

## Required follow-up

Once A1-A5 production APIs are merged, replace or supplement this mechanics scaffold with the real Runtime + SQLite simulated interval, local test tool/transport sink, reopen, revocation/cancellation race, never-list zero-invocation checks, and bounded evidence-linked return briefing. Keep the native release walkthrough and screenshot/recording as a separate required evidence class. Until then A6 is blocked; this file makes no product acceptance claim.
