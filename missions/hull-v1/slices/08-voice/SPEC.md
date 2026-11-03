---
id: OPR.99.0.17.8
slice: 08-voice
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "Built-in voice input using the best Rust speech recognition option, push-to-talk and dictation into any input, judged against Wispr Flow and Dots style UX."
depends_on: ["OPR.99.0.17.7"]
---

# Slice 08: Phase 6: Voice

## Intent

Phase 6: Voice from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. Voice input built in, starting from the best Rust speech recognition option found in research (local first where quality allows).
2. Push-to-talk and dictation into any input, including the inbox.
3. UX judged against Wispr Flow and Dots.
4. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Proof contract

- [ ] SIMPLIFY: a recorded dictation demo only. The fixed-corpus benchmark was deleted in #1226. Measured latency and accuracy on a fixed test set, recorded demo, screenshots reviewed. CI green.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Independent review approved, PRs merged to main, DECISIONS.md updated.
