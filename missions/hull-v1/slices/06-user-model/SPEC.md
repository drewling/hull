---
id: OPR.99.0.17.6
slice: 06-user-model
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "A compact model of the user's priorities, trade-offs, risk tolerance, taste and voice that is rewritten, not appended, learned from behaviour and corrections and seeded warm from existing data; then proposed answers in the decision inbox, with self-answering above a confidence bar and a review log."
depends_on: ["OPR.99.0.17.5"]
---

# Slice 06: Phase 4: User model

## Intent

Phase 4: User model from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. Compact user model of priorities, trade-offs, risk tolerance, taste and communication style, with the reasoning behind decisions. Rewritten and refined, never appended forever (size cap enforced).
2. Learns from behaviour: decisions, inbox answers, and especially corrections and overrides.
3. Warm start from existing data (chat exports, Slack, docs, past decisions such as an owner decision log).
4. Proposed answers in the inbox with confidence. Above a threshold the lead answers itself and logs it for review.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Gaps the designer's audit files for a screen this slice owns become plan items in this slice. The slice is not accepted without a designer Pass on that comparison, recorded in proof/.

## Proof contract

- [ ] Evaluation: on a held-out set of real past decisions, the model's proposed answers match the owner's at a measured rate, reported honestly. Model stays under its size cap after many updates. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
