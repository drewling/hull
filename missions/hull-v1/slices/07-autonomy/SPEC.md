---
id: OPR.99.0.17.7
slice: 07-autonomy
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "One autonomy switch for a highly autonomous team, the owner's short never-without-asking list, and a factual return briefing."
depends_on: ["OPR.99.0.17.6"]
---

# Slice 07: Phase 5: Autonomy

## Intent

Phase 5 from GOAL.md, with Tayo's October 25 simplification in [Autonomy](../../../../docs/architecture/autonomy.md). Same slice and numeric order. This is a docs-only direction change, not completed runtime behavior.

## Mini-requirements

1. One app-wide autonomy switch, presented as "I'm away". No separate self-answer switch or evaluation unlock. When enabled, ordinary blocked decisions can be answered on the user's behalf using the user model where useful.
2. Seats do ordinary work inside their project and on the machine without approval prompts. Shell and configured MCP tools are ordinary tools. Existing project-root checks stay. No six-class tool taxonomy, hash-pinned per-action approvals, policy-revision rechecks or per-class gating.
3. Only the short never-without-asking list requires a user answer: spending money, client-facing sends, and irreversible harm outside the project. It applies to the consequence, including shell and MCP calls, not to every invocation of a transport.
4. A transcript/event record of messages, decisions and basis, tool activity and results, actual usage, failures and held actions. Return briefing: what happened, decisions made and why, what still waits. Do not print secrets or claim uncertainty is success.
5. Preserve receipts, run ownership, human takeover, cancellation and recovery. No new gates or tests are introduced by this design change. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass. This restores the existing requirement, not a new gate.

## Proof contract

- [ ] Recorded away period: ordinary project work and automatic decisions proceed without approval prompts, only the three never-without-asking consequences wait for the user, and the transcript and return briefing match the actual event history. Existing CI is green.
- [ ] Independent review approved, PRs merged to main, DECISIONS.md updated.

Neither box is established by the presence/briefing storage alone. No acceptance evidence is added by this documentation change.
