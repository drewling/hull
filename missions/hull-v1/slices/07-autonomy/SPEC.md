---
id: OPR.99.0.17.7
slice: 07-autonomy
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "One autonomy switch for a highly autonomous team without approval holds, and a factual return briefing."
depends_on: ["OPR.99.0.17.6"]
---

# Slice 07: Phase 5: Autonomy

## Intent

Phase 5 from GOAL.md, with Tayo's October 25 simplification in [Autonomy](../../../../docs/architecture/autonomy.md). Same slice and numeric order. This is a docs-only direction change, not completed runtime behavior.

## Mini-requirements

1. One app-wide autonomy switch, presented as "I'm away". No separate self-answer switch or evaluation unlock. When enabled, ordinary blocked decisions can be answered on the user's behalf using the user model where useful.
2. Seats do ordinary work inside their project and on the machine without approval prompts. Shell and configured MCP tools are ordinary tools. Existing project-root checks stay. No six-class tool taxonomy, hash-pinned per-action approvals, policy-revision rechecks or per-class gating.
3. What the user asks Hull to do is the authorization. Spending money and client-facing sends are not default approval gates. No ask-first list, consequence-based gate or approval inbox hold. The seat prompt carries the soft guidance in the autonomy contract to discourage irreversible harm outside the project, not a runtime block. Work-clarification questions remain normal decisions.
4. A transcript/event record of messages, decisions and basis, tool activity and results, actual usage, failures and held actions. Return briefing: what happened, decisions made and why, what still waits. Do not print secrets or claim uncertainty is success.
5. Preserve receipts, run ownership, human takeover, cancellation and recovery. No new gates or tests are introduced by this design change. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass. This restores the existing requirement, not a new gate.

## Proof contract

- [ ] KEEP: one real away period, briefing matches history. Recorded away period: ordinary project work and automatic decisions proceed without approval prompts, no consequence category waits for user approval, and the transcript and return briefing match the actual event history. Existing CI is green.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Independent review approved, PRs merged to main, DECISIONS.md updated.

Neither box is established by the presence/briefing storage alone. No acceptance evidence is added by this documentation change.
