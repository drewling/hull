---
id: OPR.99.0.17.6
slice: 06-user-model
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "A compact model of the user's priorities, trade-offs, risk tolerance, taste and voice that is rewritten, not appended, learned from behaviour and corrections and seeded warm from existing data; then proposed answers in the decision inbox, with self-answering above a confidence bar and a review log."
depends_on: ["OPR.99.0.17.5"]
---

# Slice 06: Phase 4: User model

## Intent

Phase 4: User model from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. Compact user model of priorities, trade-offs, risk tolerance, taste and communication style, with the reasoning behind decisions. Rewritten and refined, never appended forever (size cap enforced).
2. Learns from behaviour: decisions, inbox answers, and especially corrections and overrides.
3. Warm start from existing data (chat exports, Slack, docs, past decisions such as an owner decision log).
4. Proposed answers in the inbox with confidence. Above a threshold the lead answers itself and logs it for review.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Proof contract

- [ ] Evaluation: on a held-out set of real past decisions, the model's proposed answers match the owner's at a measured rate, reported honestly. Model stays under its size cap after many updates. CI green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.
