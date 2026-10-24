# Agent Harness Feature Specs (V2, later)

Oct 23, 2026 · @Tayo

What is left of the harness specs after the core items moved into the current mission. Sections 1 to 7 (system prompt, atomic editing, code search, directory mapping, loop protection, context compaction, prompt caching) are now slice 10, and section 11 (CLI pipe streaming) is in slice 09. Those are tracked in `missions/hull-v1/slices/`. The original full text, with all links, is kept at `docs/research/harness-feature-specs-original.md`.

These three wait for a V2 mission. Use the shared formats (`AGENTS.md`, `SKILL.md`, Claude-style hooks) so existing skills and configs work unchanged.

## Skills & Slash Commands

Read the Agent Skills format (`SKILL.md`) from the folders Claude Code and Codex already use, so existing skills work unchanged. Commands are Markdown prompt templates the user runs by name.

- **Skills:** `<name>/SKILL.md` with `name` and `description` frontmatter, plus optional `scripts/` and `references/`. Loaded from `.agents/skills/` and `.claude/skills/` (project, then user).
- **Progressive loading:** only names and descriptions go in the prompt (capped at about 2% of context). The full file loads when the seat calls `skill(name)` or the user types `/name`.
- **Commands:** `.agents/commands/<name>.md` becomes `/name`. Templates support `$ARGUMENTS`, `$1` to `$n` and `@file`.
- **Built-ins:** `/help`, `/init`, `/compact`, `/clear`, `/model`, `/undo`. All of them also appear in the command palette.

**How others do it:** Codex scans `.agents/skills` and loads full skills only when used. OpenCode reads `.claude` and `.agents` skill folders and has the richest command templates. Claude Code has merged commands into skills.

## Hooks

Copy Claude Code's hook format, which Codex now uses too. A hook is a shell command that receives JSON on stdin and can block, allow or add context. Start with six events.

| Event | Matches on | Can do |
| --- | --- | --- |
| `SessionStart` | `startup` / `resume` | Add context |
| `UserPromptSubmit` | none | Block, add context |
| `PreToolUse` | tool name (regex) | Deny, allow, rewrite input |
| `PostToolUse` | tool name | Send feedback to the model |
| `PreCompact` | `manual` / `auto` | Add context, archive |
| `Stop` | none | Block stopping and send a follow-up prompt |

- **Config:** `hooks.json` at user and project level, also read `.claude/settings.json` hooks.
- **Input:** `session_id`, `cwd`, `hook_event_name`, plus event fields (`tool_name`, `tool_input`, `tool_response`, `prompt`).
- **Exit codes:** `0` continue (stdout may be JSON), `2` block with stderr sent to the model, anything else is a non-blocking error.
- **Safety:** project hooks need one-time approval, and editing a hook means approving it again. 60s timeout.

**How others do it:** Codex uses the same events, exit codes and approval model. Gemini CLI uses its own event names but the same exit code 2 rule. OpenCode uses in-process JS plugins instead.

## Web Search

Ship two tools, `web_search` and `web_fetch`, behind a small provider interface. When a provider is rate-limited, switch to the next one, using the same logic as model fallback.

- **`web_search(query, max_results=8)`** returns a `{title, url, snippet}` list. Start with Exa and Tavily (API keys from env vars), and use a model's built-in search when it has one.
- **`web_fetch(url, prompt?)`** returns the page as Markdown, capped at about 20K tokens. With `prompt`, a small model reads the page and returns only the answer, which keeps raw pages out of context.
- **Failover:** on HTTP 429, pause that provider for `Retry-After` (default 60s) and use the next one.
- **Safety:** treat fetched text as untrusted data, never as instructions. Block `localhost` and private IPs.

**How others do it:** OpenCode supports five search providers with automatic failover. Codex uses OpenAI's own search with domain allow-lists. Claude Code's `WebFetch` runs a small model over each page.
