---
id: OPR.99.0.18.2
slice: 02-hooks
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Run authored lifecycle automation with honest event-specific results."
depends_on: ["OPR.99.0.18.1"]
---

# Slice 02: Hooks

Build the Hooks capability in [GOAL-V2, section 02](../../../../GOAL-V2.md#02-hooks). GOAL-V2 is the behavior authority for configuration sources, lifecycle events, honest results, timeout and cancellation, effect safety, and shared App/CLI behavior. Hooks are authored automation under the existing autonomy contract, not an approval system.

## Proof contract

- [x] Core behavior has App/CLI evidence for context, prompt veto, pre-tool veto, and replacement input. These runs are partial evidence, not full acceptance.
- [ ] App and CLI show useful failure reasons, leave settled effects intact, prevent denied work from dispatching, apply changed configuration at the next event, and do not duplicate external effects or blindly replay uncertain effects after restart.
- [ ] App and CLI prove that a timed-out PreToolUse blocks tool dispatch and is shown as a timeout, not success. Within the same run, only an identical request under the same effective hook configuration reuses the blocked timeout result without rerunning the hook. A different request or effective configuration starts a new invocation.
- [ ] Cancellation and human control remain effective; manual and automatic PreCompact work; Stop continuation respects an explicitly configured headless limit.
