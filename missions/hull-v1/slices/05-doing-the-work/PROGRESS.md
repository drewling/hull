# Progress: Doing the work

State: in progress.

## Built

- Work creation, listing and status are available in the App and CLI. Authored input is persisted separately from dispatch; no eligible route leaves work queued, and occupied seats reject duplicate starts.
- Runtime and Store persist routine schedules, command receipts, outcomes and recovery state. Replay reuses receipts instead of duplicating sends; uncertain provider outcomes remain distinct from confirmed delivery.
- The App supports project routines, editing, pause/resume, Run now, delete confirmation and next-run previews. Scheduler catch-up, coalescing and last-run projection are implemented.
- The routine editor shows the saved weekly weekday and time zone, preserves them during unrelated edits, and carries explicit frequency changes through conflict-draft review.
- Runtime team and project tools persist membership and enforce project scope. The App has a sidebar destination for confirmed pod membership in progress.
- Seats can declare bounded work outcomes with selected evidence; assignment closure remains distinct from user acceptance. Decision answers and continuations use durable receipts and recovery.
- Runtime and Store expose mission-scoped recorded usage across direct and slice work, with currency-separated amounts and incomplete coverage. The App's selected-mission header shows cost and tokens separately, preserves known values when status is unknown, labels partial and estimated amounts, and refreshes when scoped attempts start or usage is recorded. Focused app tests cover stale refreshes, partial/unknown amounts and sub-cent costs; visual acceptance remains open.
- Store persists durable run-bound ask-user decisions, validates the exact active run/attempt and owner fence before replay, and binds command receipts to both IDs. Runtime integration remains pending.
- New Work streams provisional output and preserves authored work through restart/recovery. Seat control holds accepted delivery until handback, then replays it once.
- Runtime exposes `project.list_own_routines`, which returns a bounded page of non-deleted routines targeted to the calling seat, including saved schedule and next-run details. Listing is read-only; seat-owned creation, cancellation, interval schedules, and full restart/replay acceptance remain open. Focused Runtime coverage confirms a due one-off routine is admitted once after Runtime reopens and repeated scheduler scans do not duplicate its pending wake.

## Acceptance gaps

- Complete model-backed Routine intent in the App: the implementation asks the lead to clarify exact cadence, local time, time zone, and target when needed, and the create tool reads the saved routine back before reporting its target, schedule and next run. Focused tests cover those instructions, persisted-value formatting, readback failure without duplicate creation, and failed-send draft/toggle preservation. PR #1067's integrated head `ec0e1d5c` passed reviewer exact-head formatting, strict workspace Clippy, and serial tests, then merged as `62ba4eab` on November 2, 2026. This does not prove live App/model acceptance. The live journey still needs to verify ambiguous-schedule clarification, unavailable lead/provider recovery, and retained draft/toggle state. CLI and fake-provider coverage do not prove this journey.
- Verify the Routines screen's empty, enabled, paused and unavailable states, truthful time-zone/next-run details, selected-routine controls, direct retry for failed previews, and missed-run history after the app was stopped. A per-row retry action now exists for preview load failures; visual and live-app verification remain open.
- Routine result landing is still an acceptance gap: GOAL.md and the Slice 5 intent require scheduled work to report to the Inbox or return briefing, and IA says the Routine list shows where it lands. `RoutineDefinition` has no destination field, and scheduled admission creates standard work without routine-specific destination metadata. The return-briefing projection includes completed work outcomes, but no mapping was found that lets the Routine row truthfully name a destination. Preserve the IA requirement and resolve/verify the routing rule and list display before Slice 5 acceptance. This is separate from #1074's Retry behavior.
- Verify provider fallback through real App and CLI entrypoints with controlled failures, distinct attempts and no replay after uncertain effects. Preserve drafts and explain when no safe alternate exists.
- Complete mission-cost acceptance in the running release app across direct and slice work: exclude unrelated work and duplicate reports while including distinct billed attempts; verify complete, partial, unknown and mixed-currency states, known values with unknown status, positive sub-cent values, and attempt-start refresh. Automated selected-mission tests and app compilation pass, but visual and end-to-end acceptance remain unproven.
- Release-app takeover, handback, typing guard and held-message replay remain unproven. App sidebar rendering of confirmed pod membership and the combined end-to-end proof remain open.
- The own-routine list subproof is implemented and covered by a focused ownership-filter test. Seat-owned routine cancellation has Store coverage for owner-fence rejection after run admission, seat scoping, replay after ownership changes, and single-event attribution, plus fake-provider Runtime dispatch coverage for privacy against foreign or missing routines, own-seat cancellation, persistence and no work dispatch. A focused Runtime test also confirms a due one-off schedule is admitted once after Runtime/store reopen and repeated scheduler scans do not duplicate its pending wake. Real-model acceptance in the running App for the seat-owned create/list/cancel journey, interval schedules, mission and agent wake semantics, and lifecycle behavior beyond the focused cancellation replay test remains open.

## Next

1. Complete model-backed Routine App acceptance and the stopped-app scheduler journey.
2. Verify membership in the App and release-app control safety.
3. Complete fallback, mission-cost and combined slice proof; retain the SPEC boxes until evidenced.
