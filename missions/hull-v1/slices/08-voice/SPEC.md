---
id: OPR.99.0.17.8
slice: 08-voice
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "Built-in voice input using the best Rust speech recognition option, push-to-talk and dictation into any input, judged against Wispr Flow and Dots style UX."
depends_on: ["OPR.99.0.17.7"]
---

# Slice 08: Phase 6: Voice

## Intent

Phase 6: Voice from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. Voice input built in, starting from the best Rust speech recognition option found in research (local first where quality allows).
2. Push-to-talk and dictation into any input, including the inbox.
3. UX judged against Wispr Flow and Dots.
4. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Gaps the designer's audit files for a screen this slice owns become plan items in this slice. The slice is not accepted without a designer Pass on that comparison, recorded in proof/.

## Proof contract

- [ ] Measured latency and accuracy on a fixed test set, recorded demo, screenshots reviewed. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
