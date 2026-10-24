# Slice 07: Store and Runtime groundwork

Checked 2026-10-24 against the current implementation and official Codex, Conductor, and Linear documentation. Their app checkouts are not in the local reference set, so these patterns are sourced from the linked product docs.

## Reuse what exists

Store already closes away intervals and projects a bounded, event-derived briefing with a stable high-water cursor. The acceptance tests cover completed, failed, uncertain, answered, and waiting items. Runtime exposes presence and briefing facades. The current first “Next” item in [PROGRESS.md](PROGRESS.md) is built; do not add another briefing history store or duplicate event log.

The briefing projection identifies the source event and cursor, but its summary is not the full answer rationale. For review, the view can join the item to `Runtime::events_after` and render the durable decision answer and its provenance. Preserve any model rationale and evaluation/policy references in the answer/event at the point an automatic answer is admitted, rather than reconstructing “why” from confidence later. See [`BriefingItem`](../../../../crates/core/src/away.rs), [`Runtime::events_after`](../../../../crates/runtime/src/lib.rs), and [`DecisionAnswer`](../../../../crates/core/src/workflows/decision.rs).

## Still missing from Store and Runtime

- Store's `answer_decision` currently accepts manual answers only. Autonomy needs a distinct, validated automatic-answer transaction that records the answer and its authority/evaluation provenance atomically with the event and any continuation wake. The A2 contract is in [autonomy.md](../../../../docs/architecture/autonomy.md#store-and-w3b-join); this is not implemented yet.
- Runtime has presence and briefing methods, but no away-answer proposal/admission path. Tool registrations do not declare trusted effect risk, and tool dispatch has no away-policy/never-list broker gate. Add host-owned effect classification and fail closed for forbidden or unknown effects, with authorization tied to the exact proposed action and current policy revision. Do not treat the current presence facade as enforcement.

## Reference patterns to carry into the build

- **Codex:** automation results land in a review queue. Keep completed automatic decisions visibly reviewable, not silently folded into “done.” [Codex app announcement](https://openai.com/index/introducing-the-codex-app/) (2026-02-02).
- **Conductor:** isolate each unit of work and make its diff the review surface before integration. For Hull, make each briefing decision open its source event/answer and relevant evidence. [Workspaces and branches](https://www.conductor.build/docs/concepts/workspaces-and-branches), [workflow](https://www.conductor.build/docs/concepts/workflow).
- **Linear Inbox:** separate priority from ordinary notifications; snoozed items resurface at the selected time. Keep `Review`, `Waiting`, and resolved outcomes distinct. A snooze or dismissal must not resolve a pending decision. [Inbox](https://linear.app/docs/inbox).

**Build implication:** retain the existing Store event projection; implement the missing Store automatic-answer transaction and Runtime admission/effect gate from the A2 contract; build the return screen as an event-linked review queue with clear waiting, failure, and uncertainty states.
