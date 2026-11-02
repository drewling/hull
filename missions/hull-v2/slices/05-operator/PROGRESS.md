# Slice 05 progress

First shippable cut in PR #1097: startup preserves work under an unexpired persisted owner lease while the existing exclusive Store lock remains in place. This does not enable two-host shared-Store operation or claim full Slice 05 acceptance.

## Next, in order

1. Run one durable operator as a second headless `hull` process against the app's same SQLite Store. Establish shared-host ownership/recovery fencing so either host can close without stealing or interrupting the other's live work.
2. Add one operator prompt and staffing path that consumes lead-authored seat definitions, uses existing trusted team tools, and reports when current staffing is enough.
3. Repair through existing tools, then restart only the intended app using process/project/data-directory identity. Persist intent, stop gracefully, verify actual readiness, and keep the operator alive with its task/transcript. Show truthful sidebar/briefing reasons and costs and use existing undo where available.

## Open gaps

All SPEC proof boxes remain open. No live two-host, staffing, repair, restart, recovery, or undo proof exists. Preserve uncertain-effect and send idempotency; do not infer success from a launch request.
