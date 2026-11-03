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

1. **System prompt layers**, stable parts first so they cache: base prompt (in the binary), seat prompt (Markdown with `model`, `tools`, `permissions` frontmatter), tool guidance and MCP and skills index, `AGENTS.md` files (global, then repo root down to cwd, closest last, fall back to `CLAUDE.md`), environment (date, OS, cwd, branch) always last. 32 KiB cap on instruction files with a warning on truncation. `--system-prompt` replaces the base and `--append-system-prompt` adds. A `/context` view shows the assembled prompt and token cost per layer.
2. **Atomic editing.** `edit(path, old_string, new_string, replace_all=false)` fails on zero or multiple matches and returns the match count. Read before edit: refuse if the seat has not read the file or it changed on disk since. Matching is exact, then ignoring line endings and trailing whitespace, nothing fuzzier. `apply_patch` (V4A: Begin Patch, Add, Update, Delete, `@@` hunks, no line numbers), validate every hunk then apply all or nothing. `write` only for new files or deliberate rewrites. Atomic writes (temp file and rename) keeping line endings and mode, return a short diff. Snapshot before each turn so `/undo` works.
3. **Code search.** `grep` and `glob` on the ripgrep crates (`grep-searcher`, `ignore`), nothing extra to install. `grep`: `pattern`, `path?`, `glob?`, `-i`, `context`, `output_mode` (`files_with_matches` default, `content`, `count`), `head_limit` 250, output `path:line:text`, long lines cut at about 500 chars, note how many results were dropped. `glob` returns newest first, capped at 250. Honour `.gitignore`, `.ignore`, `.agentignore`, skip binaries and files over about 1 MB. Semantic search is not built in, it plugs in through MCP.
4. **Directory mapping.** `list_dir(path=cwd, depth=2 max 5, max_entries=500)` returns an indented tree, folders first with trailing `/`, big ignored folders collapsed to one line, same ignore rules plus `.git node_modules target dist .venv`, paths stay in the workspace, say how many entries were cut.
5. **Loop protection.** A turn is one model response with its tool calls plus running those tools. A text-only reply does not count. The count resets on each new user message. Unattended work is unlimited unless a `max_turns` limit is explicitly configured through the headless CLI; interactive work remains unlimited. Repetition detector: same tool call failing with the same error 3 times warns, 5 times blocks that call for the turn. When a limit is configured, a soft landing reminder may tell the seat to wrap up two rounds before the cap. After the configured number of tool rounds, allow one bounded tools-off landing call, then stop with `max_turns`. The text-only landing does not count as another tool round. No seat spending cap is part of this contract. On stop record the reason (`max_turns`, `loop_detected`), keep the seat resumable, post a "seat is stuck" item to the decision inbox.
6. **Context compaction.** Before each model call compact if estimated tokens exceed `context_limit - max(output_tokens, 20000)`. Prune first: old tool outputs cut to a 2,000 char head plus `[truncated]`. Then summarise older history under fixed headings (objective, decisions, done, in progress, blockers, next steps, relevant files), max about 4K tokens, written with tools off, keep the last about 8K tokens verbatim. Re-inject system prompt and `AGENTS.md` from source, never from the summary. If the provider rejects as too long, compact and retry once. Store the summary in the seat's files so it doubles as resume state. `/compact [what to keep]`.
7. **Prompt caching.** Stable order: tools, system prompt, `AGENTS.md`, conversation, volatile bits last. Append only, never rewrite earlier messages (only compaction changes history), tool definitions in a fixed order and not added or removed mid-session. Claude: top-level `cache_control: {"type": "ephemeral"}`, 1 hour TTL for seats idle over 5 minutes. OpenAI: send `prompt_cache_key = seat_id` and `prompt_cache_retention: "24h"` where supported. Record cached vs uncached tokens per turn and show hit rate and money saved per seat.
8. Each tool is reachable from the `hull` CLI and covered by tests. Tests that exercise a model path run once against a real cheap model per AGENTS.md.

## Proof contract

- [ ] SIMPLIFY: one real long task, compaction and loop stop, cache rate shown if cheap. A seat edits, searches, maps a directory and runs a long task through compaction and a loop-protection stop, in the real app and via `hull`, with cache hit rate visible. fmt, clippy, test green.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Review approved, merged to main, DECISIONS.md updated.
