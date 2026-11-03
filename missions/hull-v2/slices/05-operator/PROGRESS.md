# Slice 05 progress

PR #1097 merged as `3a0c55c5`: startup preserves work with an unexpired persisted owner lease while the existing exclusive Store lock remains. This does not establish concurrent-host safety. Slice 05 acceptance remains open.

## Next, in order

1. Run one durable operator as a second headless `hull` process against the app's same SQLite Store. Establish shared-host ownership/recovery fencing so either host can close without stealing or interrupting the other's live work.
2. Add one operator prompt and staffing path that consumes lead-authored seat definitions, uses existing trusted team tools, and reports when current staffing is enough.
3. Repair through existing tools, then restart only the intended app using process/project/data-directory identity. Persist intent, stop gracefully, verify actual readiness, and keep the operator alive with its task/transcript. Show truthful sidebar/briefing reasons and costs and use existing undo where available.

## Open gaps

- [ ] SIMPLIFY: Ctrl-C leaves a task shown as running, settle it on next start with one check. Do not add a second-process lock or cancel path. A second CLI process cannot open the Store while a `hull seat send` runs, so `hull seat stop` fails and the CLI has no cancel. Ctrl-C kills the CLI and leaves the task shown as running. Recover or settle it on next start (found 3 Nov 2026 in the Slice 03 cancel check).

All SPEC proof boxes remain open. No live two-host, staffing, repair, restart, recovery, or undo proof exists. Preserve uncertain-effect and send idempotency; do not infer success from a launch request.
