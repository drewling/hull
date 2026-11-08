---
id: OPR.99.0.17.10
slice: 10-harness-tools
mission: hull-v1
status: active
stage: wip
created: 2026-10-24
intent: "Give every conversation (seat, lead, user chat, CLI) one shared capable, cheap, safe harness that differs only by system prompt and tool set: layered system prompt, atomic editing, code search, directory mapping, loop protection, context compaction and prompt caching, built to the defaults below."
depends_on: ["OPR.99.0.17.9"]
---

# Slice 10: Harness tools

From Tayo's harness feature specs (`docs/research/harness-feature-specs-original.md`, sections 1 to 7, with reference links). Runs in numeric order after slice 09 and before slice 11, in `hull-runtime` and `hull-providers`. Use the shared formats (`AGENTS.md`) so existing configs work unchanged. Research first: cite how Claude Code, Codex, OpenCode and Aider do each item.

The [one-switch autonomy contract](../../../../docs/architecture/autonomy.md) applies throughout. Shell, MCP and ordinary in-project edits need no per-action approval. A seat file's `permissions` frontmatter is compatibility metadata, not a second permission switch or tool-class approval matrix. Preserve project-root checks. There is no ask-first list or per-action approval gate. These are planned harness requirements, not evidence of implementation.

The default base prompt includes one soft line: "Avoid irreversible harm outside the project and think twice before anything that cannot be undone." This is guidance, not a block or approval hold.

## Mini-requirements

1. **System prompt.** Use a layered prompt for each conversation, including the shared `AGENTS.md` format, applicable tool guidance and current environment.
2. **Editing and project navigation.** The shared harness provides `edit` and `apply_patch` with read-before-edit and only trivial undo, plus `grep`, `glob` and `list_dir`. Preserve existing project-root checks.
3. **Loop protection.** Use a simple, opt-in turn limit for the headless CLI. Unattended work is unlimited unless a limit is configured.
4. **Context compaction.** Summarize conversation history when needed. Use `/compact [what to keep]` for deliberate compaction. Durable todos remain in their existing Store source.
5. **Prompt caching.** Use provider prompt caching when supported and show the hit rate and savings per seat.
6. **Shared harness.** Seats, Hull chat, project leads and the headless CLI use one engine and differ only by system prompt and tool set. The app and CLI reach the same essential built-in and configured MCP tools through the existing Runtime.

## Proof contract

- [ ] OPEN: Demonstrate the shared harness in the App and CLI, including editing/search/navigation, summary-based compaction, an opt-in headless turn limit, and per-seat cache hit rate and savings.
