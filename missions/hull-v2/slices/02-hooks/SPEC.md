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

After skills and commands. Supported configuration, six events and defaults are in [GOAL-V2.md](../../../../GOAL-V2.md#02-hooks), with primary references. Hooks are ordinary authored automation under the existing one-switch contract, not a reapproval framework.

## Observable requirements

Reconciled against main `c4b2e538` on 2026-10-25: `crates/runtime/src/tools.rs` supplies process limits/registration and `crates/runtime/src/lib.rs` owns Generate admission and tool dispatch. Put hook lifecycle execution in Runtime using those paths, shared by app and CLI. Hooks are ordinary tools, recorded in the transcript, with no project-hook approval, reapproval or new gate. Preserve existing process ownership and the one-switch ask-first limits.

1. User/project hook files and the supported Claude settings subset produce one effective, visible event configuration. Duplicate imports run once; malformed or unsupported definitions identify their source and reason.
2. Each of the six events runs at its specified point. PreToolUse veto or validated replacement happens before dispatch. PostToolUse feedback describes the recorded effect and cannot claim to undo it. Context is labelled rather than inserted into the user's words.
3. Exit codes and JSON results are interpreted by event, with visible timeout, malformed-output and process failures. A failure is never displayed as a passed check. Existing process output bounds and cancellation apply.
4. Restart/retry does not duplicate uncertain hook effects. No recursive hooks or Stop continuation can defeat cancellation, human control, turn/cost limits or the three ask-first limits. Config edits apply to the next event without changing one already in flight.

## Proof contract

- [ ] A context hook and a PreToolUse veto are observed in app and CLI; the veto dispatches no tool effect.
- [ ] A post-effect error leaves the effect honestly recorded; timeout/cancellation and a Stop continuation respect existing terminal limits.
- [ ] Normal local checks and one review are complete, merged to main. Existing designer review applies to any new UI, with no new gate or test suite.
