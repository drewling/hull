---
id: OPR.99.0.17.5
slice: 05-doing-the-work
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "Projects, missions and ad-hoc work routed to the right seats, one decision inbox with escalation and one-tap answers routed back, native routines and one-off scheduling that wake dormant seats and report to the inbox or briefing."
depends_on: ["OPR.99.0.17.4"]
---

# Slice 05: Phase 3: Doing the work

## Intent

Phase 3: Doing the work from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. Projects, optional missions and slices, and ad-hoc work routed to the right seat. Team composition includes project-local pod creation and seat assign/move/unassign as Runtime commands that agents call. People do not compose the team in the UI.
2. Decision inbox: questions escalate seat to lead to advisor to user; each item shows who asks, what is blocked and a suggested answer; one-tap answer routes back.
3. Routines (recurring) and one-off schedules that wake dormant seats and deliver results to the inbox or briefing.
4. Inbox and notifications designed so remote delivery can be added later.
5. Planned mission creation adds one mode control to New Work and extends the existing CLI creation inputs, without a new screen. Both modes use the same structure and require a goal and done condition: **Defined** starts with a known slice plan; **Open-ended** has a lead seat that adds slices as it learns what comes next and may work toward a finite goal.
6. Extend the existing routine scheduler and seat tool so seats can schedule, list and cancel their own wake-ups. Add interval schedules in minutes or hours alongside one-off date/time, daily and weekly. Mission check-ins are routines targeted to the mission lead, not a second scheduler. These extensions are planned, not implemented.
7. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Team composition ownership

Slice 05 owns creating named pods and assigning seats as Runtime commands. Agents manage the team (Tayo, 2026-10-26): they create pods and seats and assign, move and unassign seats through those commands, including when generating a team for new work. The app only displays the team, in the sidebar tree ([spec](../../../../docs/design/screens/sidebar.md)). There is no Pod control and no manage-pods screen. The one manual team control in the UI is changing a seat's provider and model. A seat belongs to at most one pod. Pods are a sidebar level inside a project, never a second runtime.

Store persists membership and command receipts, Runtime validates the project and exposes commands/reads, and App renders confirmed membership or a retryable error. Assignment does not wake, restart or change ownership of a seat. This is planned work, not a claim that composition or seat generation exists. Finish the preceding slice 05 work first, then this composition capability before slice 06 acceptance. Current PRs continue.

## Proof contract

- [ ] KEEP: the core job, one real run. End-to-end: an ad-hoc task and a mission slice both complete; an escalated question is answered in one tap and the seat continues; a routine wakes a dormant seat on time; an agent can create project pods and assign, move and unassign seats with retry and restart persistence, and the sidebar shows the result. CI green.
- [ ] SIMPLIFY: missions keep goal and done condition, check-ins reuse routines. A defined and an open-ended mission each retain their goal and done condition; the open-ended lead adds a slice, and a lead-targeted check-in uses the existing routine scheduler.
- [ ] SIMPLIFY: a seat can schedule and cancel a wake-up, and it survives restart. Drop the claim and replay-protection proof. A seat schedules, lists and cancels its own one-off, interval, daily and weekly wake-ups; invalid intervals are rejected at creation, and scheduled work survives restart with durable occurrence claims and replay protection. This does not claim exactly-once external effects.
  - [x] A seat can list a bounded page of its non-deleted routines, with schedule and next-run details, without exposing routines targeted to other seats.
- [ ] CUT: alpha has no real user data, no historical-run compatibility needed. Historical routine-run compatibility: terminal occurrences with missing optional task or obligation links do not break the routine list; the declared result stays unavailable unless its exact persisted binding can be proven. The v21-to-v22 migration copies occurrence JSON unchanged, so current admission checks do not prove compatibility with older or imported records.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Independent review approved, PRs merged to main, DECISIONS.md updated.
