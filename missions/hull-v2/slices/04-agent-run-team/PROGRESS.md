# Slice 04 progress

## Current state

Lead designation and trusted Runtime authority are implemented. A lead-only delegation path durably creates owned work, authored input and wake intent. App host delivery discovers persisted secondary projects and resumes eligible wakes after restart. Scripted-provider tests cover secondary-root isolation and archived-wake recovery, but not real-model team behavior. Leads can update an existing portable lead-seat instruction file after reading its current revision; the replacement is staged, source-revision checked, and invalidates undo for that tool round.

The trusted lead can read the current project's mission and slice tree through `project.list_missions`, and create a mission through `project.create_mission`. Creation is project-scoped, checked against the active project-lead identity, and reuses the existing `CreateMission` command with stable IDs derived from the tool-call ID. Focused tests cover lead creation, worker denial, project isolation, exact-call replay and changed-payload rejection. This first cut does not establish real-model or full Slice 04 acceptance.

## Open gaps

- Complete authored seat definitions, full default lead behavior and general workspace definition revision/conflict handling beyond the existing lead-instruction update path.
- Add visible recovery for missing project roots and route/credential failures.
- Complete block/resume, ask-lead, atomic handoff and exact-retry behavior without a duplicate successor.
- Complete live sidebar/tree and briefing updates, receipt-backed undo, and real lead/worker app acceptance. The existing `CreateMission` store workflow still records the event actor as the user, so this tool does not yet attribute mission creation to the lead in the event. All SPEC proof boxes remain open. Operator staffing belongs to slice 05.
