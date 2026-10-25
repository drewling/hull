---
id: OPR.99.0.18.1
slice: 01-skills-and-commands
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Reuse existing skill files and invoke named workflows with visible sources."
depends_on: ["OPR.99.0.17"]
---

# Slice 01: Skills and commands

First in V2. Detailed defaults and primary references are in [GOAL-V2.md](../../../../GOAL-V2.md#01-skills-and-slash-commands). Do not move V1 tools or their acceptance into this slice.

## Observable requirements

Reconciled against main `c4b2e538` on 2026-10-25: `crates/runtime/src/lib.rs` owns Generate and its prompt/tool loop, `crates/runtime/src/host_config.rs` is shared bootstrap, and `crates/app/src/shell/palette_interactions.rs` owns existing palette actions. Add discovery/loading at the shared Runtime seam and reuse app actions, not a second runner. Skill metadata grants no authority under the one-switch contract. Missing built-in operations must be implemented honestly, not presented as already available.

1. Project/user skill discovery follows the specified precedence. The user sees the source and description; invalid files and collisions have useful diagnostics without hiding valid entries.
2. A seat loads the selected full skill only when invoked, then supporting files as needed. The prompt/transcript shows what was loaded, and restart rediscovers the same configured sources without silently changing past context.
3. A user invokes a Markdown command with arguments and a file reference from the app and CLI. Expansion is a labelled layer, not a hidden rewrite of their words or an implicit shell action. Skill, command and built-in name collisions have the documented winner.
4. Composer discovery and the command palette offer the same keyboard paths and honest empty/error states. The listed built-ins reuse existing operations, with `/clear` retaining durable work and `/init` not overwriting an existing instruction file silently.

## Proof contract

- [ ] A real seat uses an existing skill and a user runs a custom command in app and CLI, with its source and expansion observable.
- [ ] Duplicate/invalid sources, on-demand loading and restart discovery behave as specified; UI evidence includes empty/error states.
- [ ] Normal local checks, one review and the existing designer pass for UI work are complete, merged to main. No new gate or test suite.
