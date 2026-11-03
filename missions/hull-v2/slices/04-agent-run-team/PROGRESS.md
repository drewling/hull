# Slice 04 progress

## Current state

Lead designation and trusted Runtime authority are implemented. A lead-only delegation path durably creates owned work, authored input and wake intent. App host delivery discovers persisted secondary projects and resumes eligible wakes after restart. Scripted-provider tests cover secondary-root isolation and archived-wake recovery, but not real-model team behavior. Leads can update an existing portable lead-seat instruction file after reading its current revision; the replacement is staged, source-revision checked, and invalidates undo for that tool round. `newer_lead_instruction_contents_survive_a_staged_write_conflict` verifies that if newer authored bytes replace the target after staging, installation reports `TargetChanged`, preserves those bytes, and leaves the portable source revision unchanged. The broader workspace and restart proof remains open.

The trusted lead can read the current project's mission and slice tree through `project.list_missions`, and create a mission through `project.create_mission`. The tool uses stable IDs derived from the tool-call ID and a Store transaction that checks the live run fence and active project-lead identity with the mission write. Its event is attributed to `Actor::Seat(lead)`. The user-facing `RuntimeCommand::CreateMission` path remains attributed to `Actor::User`. Focused tests cover lead creation, worker denial, project isolation, attribution, exact replay after Store reopen, and changed-payload rejection. This branch adds `project.create_seat` for the trusted Lead and delivers its first instructions as durable lead work. `cargo test --locked -p hull-runtime designated_lead_can_create_seat_and_manage_project_pods` covers lead creation and worker denial. This first cut does not establish real-model or full Slice 04 acceptance.

Real-model proof of the portable instruction updater (3 Nov 2026, candidate `4a5f7982`, scratch data dir, throwaway portable project, Haiku low via the `hull` CLI): the seat read `roles/builder.md`, called `project.update_lead_seat_instructions`, and the file changed to the requested text with the reply "undo is available". `hull seat ID undo` then restored the original file. Not shown: the App path and conflict handling.

## Open gaps

- Run one real Haiku-low Lead turn after merge to verify `project.create_seat`, seat visibility in the sidebar, and the first delegated task; this remains open alongside real lead/worker App acceptance.
- Complete authored seat definitions, full default lead behavior and general workspace definition revision/conflict handling beyond the existing lead-instruction update path.
- Add visible recovery for route/credential failures. Missing and unavailable project roots now surface in the team tree and direct users to Project Home recovery (code commit `637184f0`; `cargo test -p hull-app pathless_missing_root_renders_notice_without_retry`: 1 passed).
- Complete block/resume, ask-lead, atomic handoff and exact-retry behavior without a duplicate successor.
- Complete live sidebar/tree and briefing updates, receipt-backed undo, and real lead/worker app acceptance. All SPEC proof boxes remain open. Operator staffing belongs to slice 05.

- 2026-11-03, candidate 4a5f7982, debug build, offscreen App plus Haiku low: New Work Cmd+Enter with the Routine toggle sent a routine request to the lead. The lead asked for the time zone, then saved a weekdays 09:00 Europe/London routine for the seat, confirmed by `hull routine list`. Gaps: the Routine toggle shows no result on click alone, each send appears as a separate Active work row with "Scope unavailable", and the App Routines list screen was not captured.
