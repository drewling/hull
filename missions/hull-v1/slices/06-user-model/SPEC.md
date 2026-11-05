---
id: OPR.99.0.17.6
slice: 06-user-model
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "A compact model of the user's priorities, trade-offs, risk tolerance, taste and voice that is rewritten, not appended, and learned only from Hull's observed behaviour and corrections. Proposed answers in the decision inbox remain deferred. Automatic answers use slice 07's one autonomy switch, not a confidence permission gate."
depends_on: ["OPR.99.0.17.5"]
---

# Slice 06: Phase 4: User model

## Intent

Phase 4: User model from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. Compact user model of priorities, trade-offs, risk tolerance, taste and communication style, with the reasoning behind decisions. Rewritten and refined, never appended forever (size cap enforced).
2. Learns from behaviour: decisions, inbox answers, and especially corrections and overrides.
3. No external import or seeding. Learn only from behavior Hull observes in use, including decisions, Inbox answers, corrections and overrides.
4. Proposed answers in the Inbox remain deferred. Manual answers remain available, and the model is learned and rebuilt from Hull behavior. Slice 07 enables automatic answers through the one autonomy switch and logs them for review, without a separate confidence or evaluation unlock.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Proof contract

