# Slice 05 progress

PR #1097 merged as `3a0c55c5`: startup preserves work with an unexpired persisted owner lease while the existing exclusive Store lock remains. This does not establish concurrent-host safety. Slice 05 acceptance remains open.

Runtime's `designated_lead_can_create_seat_and_manage_project_pods` test (4 Nov 2026, temporary Store and fake provider) now asserts the designated Lead receives operator guidance as a System message. Real scratch-Store proof remains open.

## Next, in order

1. Prove hire, delegation, one real repair, and briefing on a scratch Store with GPT-6 Luna low. Never use the normal Store.
2. Keep app self-restart open unless the complete persisted-intent, graceful-close, same-`--data-dir` OS relaunch, and readiness/reporting path fits the approved ~100-line limit and is proven. Headless `hull` may take the exclusive Store lock only while the app is closed.

## Open gaps

- [ ] OPEN: at next start, mark running tasks interrupted. Nothing more, no second-process lock or cancel path. A second CLI process cannot open the Store while a `hull seat send` runs, so `hull seat stop` fails and the CLI has no cancel. Ctrl-C kills the CLI and leaves the task shown as running. Recover or settle it on next start (found 3 Nov 2026 in the Slice 03 cancel check).

All SPEC proof boxes remain open. No live two-host, staffing, repair, restart, recovery, or undo proof exists. Preserve uncertain-effect and send idempotency; do not infer success from a launch request.
