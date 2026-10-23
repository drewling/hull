---
id: OPR.99.0.17.7
slice: 07-autonomy
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "Away mode switch that raises autonomy with a never-without-asking list, and a return briefing of what happened, which decisions were made and why, and what still waits."
depends_on: ["OPR.99.0.17.6"]
---

# Slice 07: Phase 5: Autonomy

## Intent

Phase 5: Autonomy from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. Away mode switch that raises autonomy.
2. A short never-without-asking list (spending money, client-facing sends, irreversible actions), enforced, not advisory.
3. Return briefing: what happened, decisions made on the user's behalf and why, what still waits.
4. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Gaps the designer's audit files for a screen this slice owns become plan items in this slice. The slice is not accepted without a designer Pass on that comparison, recorded in proof/.

## Proof contract

- [ ] Simulated away period: blocked items get decided per the user model, never-list actions are held, and the briefing is accurate against the event log. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
