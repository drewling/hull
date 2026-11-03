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

First in V2. [GOAL-V2](../../../../GOAL-V2.md#01-skills-and-slash-commands) is the capability source. Hull supports a bounded compatibility subset, not a plugin or vendor-parity platform. One-switch autonomy applies; imported metadata never grants authority.

## Observable requirements

1. **Discover skills by project.** Read project and user `.agents/skills/` and `.claude/skills/` definitions with required name and description. Project definitions win; `.agents` wins within a scope. Report malformed and duplicate sources without hiding valid entries. Use the active project, not a daemon-wide working directory.
2. **Load skills on demand.** Put names and descriptions, not bodies, in the bounded index and disclose omissions. `skill(name)` and `/name` load the same entry and supporting files relative to its source, subject to existing root checks. Record the selected source and content used so later disk edits do not rewrite earlier turns. Respect explicit metadata disabling model invocation without creating a permission system.
3. **Run custom commands visibly.** Read project/user `.agents/commands/` and compatible `.claude/commands/` Markdown. Expand full and positional arguments and checked `@file` references deterministically. Attach the expansion as a labelled instruction layer without changing the user's original message. Never execute shell text implicitly. Built-ins win collisions, then custom commands, then skill shortcuts; report competing sources.
4. **Share app and CLI behavior.** Composer discovery and the command palette use the same project-scoped registry as CLI. Show source, description, keyboard invocation, and useful empty, unavailable, malformed and load-error states. Refresh/restart rediscovers configured files without duplicate invocation or a second authoritative cache.
5. **Keep built-ins as operations.** `/help`, `/init`, `/compact`, `/clear`, `/model` and `/undo` use their existing operations. Implement an operation before advertising it. `/clear` preserves durable work and transcript history. `/init` previews rather than silently replacing an existing instruction file. Existing ownership, human-control, cancellation and harness limits remain.

## Proof contract

- [ ] KEEP: this is the feature. A real seat loads a skill on demand and runs a custom command with arguments and file context through app and CLI. Source, original message and expansion are visible.
- [ ] SIMPLIFY: prove project isolation, precedence and one malformed entry in one run; the rest is unit-test territory. Project isolation, precedence, malformed/duplicate entries, long-name parsing, disabled invocation, refresh/restart and missing resources behave as specified. Built-ins remain distinct operations.
- [x] Running-app evidence covers keyboard discovery and empty/error states. Use normal local checks, review and existing design review. No new gate or mandatory test suite.
