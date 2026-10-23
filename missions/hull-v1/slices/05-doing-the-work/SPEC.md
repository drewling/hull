---
id: OPR.99.0.17.5
slice: 05-doing-the-work
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "Projects, missions and ad-hoc work routed to the right seats, one decision inbox with escalation and one-tap answers routed back, native routines and one-off scheduling that wake dormant seats and report to the inbox or briefing."
depends_on: ["OPR.99.0.17.4"]
---

# Slice 05: Phase 3: Doing the work

## Intent

Phase 3: Doing the work from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. Projects, optional missions and slices, and ad-hoc work routed to the right seat.
2. Decision inbox: questions escalate seat to lead to advisor to user; each item shows who asks, what is blocked and a suggested answer; one-tap answer routes back.
3. Routines (recurring) and one-off schedules that wake dormant seats and deliver results to the inbox or briefing.
4. Inbox and notifications designed so remote delivery can be added later.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Gaps the designer's audit files for a screen this slice owns become plan items in this slice. The slice is not accepted without a designer Pass on that comparison, recorded in proof/.

## Proof contract

- [ ] End-to-end: an ad-hoc task and a mission slice both complete; an escalated question is answered in one tap and the seat continues; a routine wakes a dormant seat on time. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
