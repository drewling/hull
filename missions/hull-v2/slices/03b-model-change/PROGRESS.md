# Slice 03b progress

Planned, not started. After 03, before 04. No proof is claimed. Use existing route, seat event/receipt and immutable attempt paths; no new table or crate without bringing the concrete need to main-lead.

## Next, in order

1. **Pending selection and admission boundary.** Files: focused new `crates/runtime/src/seat_model.rs`, registration/facade in `lib.rs`, existing `host_config.rs`, Store seat event/receipt projection. Build: validate the configured target, record last-selection-wins pending/current state, apply once at idle/terminal boundary serialized with admission, retain current attempt route. Done check: busy selection, supersession, invalid route, two-host race and restart preserve correct current/pending state without dispatching a run or resetting limits.
2. **Use the existing picker.** Files: `crates/app/src/seat_view.rs`, its Runtime adapter in `runtime_data/`, and the current picker/route selection owner. Build: show current and pending provider/model, keyboard selection and honest errors, using the shared facade rather than rewriting an active request. Done check: one tiny real run finishes on the old route, next run uses the new route, both usage attributions stay correct; normal light/dark UI evidence and review, no new gate.

## Acceptance gaps

All SPEC boxes remain unchecked. A pending UI field alone does not prove durable next-turn behavior. No new storage schema is approved by this plan.
