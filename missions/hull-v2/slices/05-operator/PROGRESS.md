# Slice 05 progress

PR #1097 merged as `3a0c55c5`: startup preserves work with an unexpired persisted owner lease while the existing exclusive Store lock remains. This does not establish concurrent-host safety. Slice 05 acceptance remains open.

Runtime's `designated_lead_can_create_seat_and_manage_project_pods` test (4 Nov 2026, temporary Store and fake provider) asserts the designated Lead receives operator guidance as a System message. The real GPT-6 Luna low Runtime run `01a1a60a-5819-716c-9974-1bc6625d7f29` ran as the designated operator on the approved scratch project, repaired `total.py`, and added `test_total.py`; the transcript reports 2 passed and an independent `pytest -q` returned 2 passed. `generation_admission::add_operator_instructions` inserts the System guidance before the provider call. The transcript does not persist this synthetic System message, so the exact real provider payload is not independently inspectable. The run found one Lead, no active missions and an empty saved plan, correctly reported no useful hire and created no seat. This verifies the instruction injection mechanism and real repair/no-hire behavior, not useful-staffing hiring, briefing or restart/recovery.

## Next, in order

1. Prove useful-staffing hire and delegation from a lead-authored seat-purpose prompt, then verify the running-app sidebar/return briefing. The completed scratch run showed the ordinary no-hire path: one Lead, no missions, empty saved plan. Never use the normal Store.
2. Keep app self-restart open unless the complete persisted-intent, graceful-close, same-`--data-dir` OS relaunch, and readiness/reporting path fits the approved ~100-line limit and is proven. Headless `hull` may take the exclusive Store lock only while the app is closed.

## Open gaps

- [ ] OPEN: at next start, mark running tasks interrupted. Nothing more, no second-process lock or cancel path. A second CLI process cannot open the Store while a `hull seat send` runs, so `hull seat stop` fails and the CLI has no cancel. Ctrl-C kills the CLI and leaves the task shown as running. Recover or settle it on next start (found 3 Nov 2026 in the Slice 03 cancel check).
- [ ] OPEN: A useful-staffing scenario that consumes a lead-authored seat-purpose prompt, creates a seat, delegates real work and reports the result. The no-hire scratch run does not prove this path.
- [ ] OPEN: Sidebar/return briefing evidence for reasons and costs, with safe team/file undo, project isolation and user controls kept honest.

The instruction-injection mechanism, real-repair and ordinary no-hire proof boxes are complete. Exact provider-payload inspection, useful hire/delegation, briefing, app restart and next-start recovery remain unproven. Preserve uncertain-effect and send idempotency; do not infer success from a launch request.
