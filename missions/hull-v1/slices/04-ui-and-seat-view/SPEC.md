---
id: OPR.99.0.17.4
slice: 04-ui-and-seat-view
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "App shell to the Zed and Zeron standard, keyboard-first with a command palette, and a seat view of every seat in a project: live activity, transcript and terminal, take over and hand back with a typing guard. Screenshot-reviewed against references."
depends_on: ["OPR.99.0.17.3"]
---

# Slice 04: Phase 2: UI and seat view

## Intent

Phase 2: UI and seat view from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. App shell to the Zed/Zeron standard, keyboard-first, command palette from day one. Mobbin and Zed/Zeron references cited.
2. Seat view: every seat in a project, live status, open transcript or terminal, take over and hand back.
3. Typing guard: automatic messages never land in a seat the user is operating.
4. Fast: cold start and frame-time budgets set in the ADR and measured.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Gaps the designer's audit files for a screen this slice owns become plan items in this slice. The slice is not accepted without a designer Pass on that comparison, recorded in proof/.

## Proof contract

- [ ] Screenshots of every screen and state reviewed against references, issues fixed, review notes in proof/.
- [ ] Takeover/handback and typing guard proven with a recorded run. Budgets measured. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
