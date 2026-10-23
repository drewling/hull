---
id: OPR.99.0.17.7
slice: 07-autonomy
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "Away mode switch that raises autonomy with a never-without-asking list, and a return briefing of what happened, which decisions were made and why, and what still waits."
depends_on: ["OPR.99.0.17.6"]
---

# Slice 07: Phase 5: Autonomy

## Intent

Phase 5: Autonomy from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. Away mode switch that raises autonomy.
2. A short never-without-asking list (spending money, client-facing sends, irreversible actions), enforced, not advisory.
3. Return briefing: what happened, decisions made on the user's behalf and why, what still waits.
4. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Proof contract

- [ ] Simulated away period: blocked items get decided per the user model, never-list actions are held, and the briefing is accurate against the event log. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.
