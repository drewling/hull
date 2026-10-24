---
id: OPR.99.0.18.2
slice: 02-hooks
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Claude-format hooks can block, allow or add context at six lifecycle events."
depends_on: []
---

# Slice 2: Hooks

Full requirements: section "Hooks" in [GOAL-V2.md](../../../../GOAL-V2.md). Research first and cite how Claude Code, Codex and OpenCode do it.

## Proof contract

- [ ] A PreToolUse hook blocks a tool call and the seat sees the reason in the real app and via `hull`, fmt, clippy, test green.
- [ ] Review approved, merged to main, DECISIONS.md updated.
