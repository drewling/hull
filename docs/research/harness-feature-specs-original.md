# Agent Harness Feature Specs

Oct 23, 2026 · @Tayo

Harness specs for the Rust agent app, ordered by what the Foundation phase needs first. Each feature is kept to the essentials: what to build, the defaults, and one line on how Claude Code, Codex, OpenCode and others do it. Use the shared formats (`AGENTS.md`, `SKILL.md`, Claude-style hooks) so existing skills and configs work unchanged.

## 1. System Prompt

Build each seat's prompt from fixed layers, with the stable parts first so they cache. Users customise mainly through `AGENTS.md` and per-seat prompts; replacing the base prompt is a power-user option.

1. Base prompt (built into the binary)
2. Seat prompt: a Markdown file with frontmatter (`model`, `tools`, `permissions`) whose body is that seat's role
3. Tool guidance, MCP server instructions, skills index
4. `AGENTS.md` files: global, then repo root down to cwd (closest file last, so it wins); fall back to `CLAUDE.md` per directory
5. Environment: date, OS, cwd, git branch — always last

- **Size cap:** 32 KiB combined for instruction files; warn when truncated.
- **Overrides:** `--system-prompt` replaces the base; `--append-system-prompt` adds to it.
- **Visibility:** `/context` shows the assembled prompt and the token cost of each layer.

**How others do it:** Codex joins `AGENTS.md` files from root to cwd under a 32 KiB cap ([Codex AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md.md)). OpenCode reads `AGENTS.md` only and supports extra instruction files by glob ([OpenCode instructions](https://opencode.ai/v2/docs/instructions/)). Claude Code offers replace and append flags.

## 2. Atomic Editing

The default `edit` tool is exact search/replace. For OpenAI models trained on it, add `apply_patch` (Codex's V4A format). `write` is only for new files or deliberate full rewrites.

- **`edit(path, old_string, new_string, replace_all=false)`:** fail if `old_string` matches zero times or more than once, and return the match count so the model can widen its anchor.
- **Read before edit:** refuse if the seat hasn't read the file, or if the file changed on disk since it last did. This stops one seat overwriting another's work.
- **Matching:** exact, then ignore line endings and trailing whitespace. Nothing fuzzier; an ambiguous match is an error.
- **`apply_patch`:** `*** Begin Patch` … `*** End Patch` with `Add` / `Update` / `Delete File` operations and `@@` context hunks (` `, `-`, `+` lines), with no line numbers. Check every hunk first, then apply all or nothing.
- **Writes:** atomic (temp file + rename), keeping line endings and file mode. Return a short diff of what changed.
- **Undo:** snapshot files before each turn so `/undo` can roll back.

**How others do it:** Claude Code, OpenCode and Gemini CLI use `old_string`/`new_string` replacement ([Gemini CLI file tools](https://www.geminicli.com/docs/tools/file-system)). Codex uses V4A patches anchored on surrounding code ([V4A format](https://codex.danielvaughan.com/2026/03/31/codex-cli-apply-patch-v4a-diff-format/)). Aider picks an edit format per model ([Aider edit formats](https://aider.chat/docs/more/edit-formats.html)).

## 3. Code Search

Ship `grep` and `glob` built on ripgrep's Rust crates (`grep-searcher`, `ignore`), so there's nothing extra to install. Semantic search isn't built in: plug it in through MCP (e.g. CocoIndex or SymDex) for repos that need it.

- **`grep`:** `pattern` (regex), `path?`, `glob?` (`*.rs`), `-i`, `context`, `output_mode` (`files_with_matches` default, `content`, `count`), `head_limit` (default 250). Output `path:line:text`, long lines cut at \~500 chars, with a note on how many results were dropped.
- **`glob`:** `pattern`, `path?`. Returns paths newest first, capped at 250.
- **Ignore rules:** `.gitignore`, `.ignore` and an `.agentignore`; skip binaries and files over \~1 MB.
- **Later:** an `lsp` tool for go-to-definition and find-references.

**How others do it:** OpenCode's `grep` and `glob` use ripgrep and respect `.gitignore` ([OpenCode tools](https://opencode.ai/docs/tools)). Claude Code's `Grep` uses the same output modes. Codex has no built-in semantic index; users add one through MCP ([Codex semantic search](https://codex.danielvaughan.com/2026/04/27/codex-cli-semantic-code-search-cocoindex-symdex-gitnexus-codebase-navigation/)).

## 4. Directory Mapping

Ship a `list_dir` tool that returns a depth-limited tree, so a seat can get its bearings in one call instead of several `ls` turns.

- **Params:** `path` (default cwd), `depth` (default 2, max 5), `max_entries` (default 500).
- **Output:** an indented tree, folders first, with a trailing `/` on folders. Big ignored folders collapse to one line (`node_modules/ (12,431 files, ignored)`).
- **Ignore rules:** the same as `grep`, plus defaults (`.git`, `node_modules`, `target`, `dist`, `.venv`).
- **Limits:** past `max_entries`, say how many entries were cut and suggest a narrower path. Paths stay inside the workspace.
- **Later:** an Aider-style repo map (tree-sitter symbols ranked with PageRank, \~1K tokens) added to a seat's first turn.

**How others do it:** Gemini CLI's `list_directory` lists one level and respects `.gitignore` ([Gemini CLI file tools](https://www.geminicli.com/docs/tools/file-system)). Claude Code and Codex use `glob` and shell `ls`. Aider builds a ranked repo map ([RepoMapper](https://github.com/pdavis68/RepoMapper)).

## 5. Loop Protection

Use a repetition detector to catch the same failing call early. The original design proposed a hard turn cap for unattended seats; current Runtime work is unlimited unless a per-seat limit is explicitly configured. Interactive sessions remain unlimited.

- **Turn:** one model response with tool calls, plus running those tools. A text-only reply doesn't count. The count resets on each new message.
- **Original proposal, superseded by current Runtime behavior:** `max_turns = 20` for unattended work (routines, scheduled tasks, away mode, headless runs). Current unattended work is unlimited unless a per-seat limit is explicitly configured.
- **Repetition detector:** the same tool call failing with the same error 3 times triggers a warning to try a different approach; 5 times blocks that call for the rest of the turn.
- **Original soft-landing proposal:** 2 turns before a configured cap, tell the seat to wrap up. On the last capped turn, turn tools off so it has to reply in text.
- **Spend cap:** optional `max_budget_usd` per seat or mission.
- **On stop:** record why (`max_turns`, `loop_detected`, `budget`), keep the seat resumable, and post a "seat is stuck" item to the decision inbox instead of failing silently.

**How others do it:** Claude Code and its Agent SDK offer `max_turns` and `max_budget_usd`, both unlimited by default ([Agent loop docs](https://code.claude.com/docs/en/agent-sdk/agent-loop)). Gemini CLI watches for repeated identical tool calls. OpenCode caps each agent's iterations with `steps`.

## 6. Context Compaction

When a seat's context nears its limit, trim old tool output first, then swap older history for a structured summary and keep the recent turns word for word. Store the summary in the seat's files so it also works as resume state after a restart.

- **Trigger:** before each model call, compact if estimated tokens > `context_limit − max(output_tokens, 20000)`.
- **Prune first:** cut old tool outputs to a 2,000-char head plus a `[truncated]` marker before spending an LLM call.
- **Summary:** fixed headings — objective, decisions, done, in progress, blockers, next steps, relevant files. Max \~4K tokens, written with tools off.
- **Keep a tail:** the last \~8K tokens stay word for word.
- **Re-inject:** rebuild the system prompt and `AGENTS.md` from source, never from the summary.
- **Overflow:** if the provider rejects the request as too long, compact and retry once.
- **Manual:** `/compact [what to keep]`.

**How others do it:** OpenCode uses this exact threshold, summary and tail design ([OpenCode compaction](https://v2.opencode.ai/compaction)). Claude Code trims bulky tool results early and accepts focus text on `/compact`. Codex compacts on OpenAI's servers into an encrypted blob you can't read ([comparison](https://codex.danielvaughan.com/2026/04/14/context-compaction-deep-dive-codex-cli-claude-code-opencode/)).

## 7. Prompt Caching

Keep the start of every request identical from turn to turn so the provider's cache hits; cached input costs about a tenth of the normal price. With many seats running, this is the biggest cost lever. It also needs a small provider-specific flag.

- **Stable start:** tools → system prompt → `AGENTS.md` / skills → conversation. Anything that changes (date, git status) goes at the end.
- **Append only:** never rewrite or reorder earlier messages. Only compaction changes history.
- **Stable tools:** write tool definitions in a fixed order, and don't add or remove tools mid-session.
- **Claude:** turn on automatic caching (a top-level `cache_control: {"type": "ephemeral"}`). Use the 1-hour TTL for seats that sit idle for more than 5 minutes.
- **Codex / OpenAI:** caching is automatic. Send `prompt_cache_key = seat_id` and `prompt_cache_retention: "24h"` where the model supports it.
- **Show it:** record cached vs uncached tokens per turn, and show the hit rate and money saved per seat.

**How others do it:** Claude Code keeps tools, the system prompt and `CLAUDE.md` as a cached prefix ([Agent loop docs](https://code.claude.com/docs/en/agent-sdk/agent-loop)). OpenAI's guide warns that rewriting history or changing tools resets the cache ([OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching), [Anthropic prompt caching](https://platform.claude.com/docs/build-with-claude/prompt-caching)).

## 8. Skills & Slash Commands

Read the Agent Skills format (`SKILL.md`) from the folders Claude Code and Codex already use, so existing skills work unchanged. Commands are Markdown prompt templates the user runs by name.

- **Skills:** `<name>/SKILL.md` with `name` and `description` frontmatter, plus optional `scripts/` and `references/`. Loaded from `.agents/skills/` and `.claude/skills/` (project, then user).
- **Progressive loading:** only names and descriptions go in the prompt (capped at \~2% of context). The full file loads when the seat calls `skill(name)` or the user types `/name`.
- **Commands:** `.agents/commands/<name>.md` → `/name`. Templates support `$ARGUMENTS`, `$1`…`$n` and `@file`.
- **Built-ins:** `/help`, `/init`, `/compact`, `/clear`, `/model`, `/undo`. All of them also appear in the command palette.

**How others do it:** Codex scans `.agents/skills` and loads full skills only when used ([Codex skills](https://learn.chatgpt.com/docs/build-skills.md)). OpenCode reads `.claude` and `.agents` skill folders and has the richest command templates ([OpenCode skills](https://opencode.ai/docs/skills), [OpenCode commands](https://opencode.ai/docs/commands/)). Claude Code has merged commands into skills.

## 9. Hooks

Copy Claude Code's hook format: Codex now uses the same one. A hook is a shell command that receives JSON on stdin and can block, allow or add context. Start with six events.

| Event | Matches on | Can do |
| --- | --- | --- |
| `SessionStart` | `startup` / `resume` | Add context |
| `UserPromptSubmit` | — | Block, add context |
| `PreToolUse` | tool name (regex) | Deny, allow, rewrite input |
| `PostToolUse` | tool name | Send feedback to the model |
| `PreCompact` | `manual` / `auto` | Add context, archive |
| `Stop` | — | Block stopping and send a follow-up prompt |

- **Config:** `hooks.json` at user and project level; also read `.claude/settings.json` hooks.
- **Input:** `session_id`, `cwd`, `hook_event_name`, plus event fields (`tool_name`, `tool_input`, `tool_response`, `prompt`).
- **Exit codes:** `0` continue (stdout may be JSON); `2` block, with stderr sent to the model; anything else is a non-blocking error.
- **Safety:** project hooks need one-time approval, and editing a hook means approving it again. 60s timeout.

**How others do it:** Codex uses the same events, exit codes and approval model ([Codex hooks](https://learn.chatgpt.com/docs/hooks.md)). Gemini CLI uses its own event names (`BeforeTool`, `AfterTool`) but the same rule that exit code 2 blocks ([comparison](https://lilting.ch/en/articles/gemini-cli-hooks-research)). OpenCode uses in-process JS plugins instead.

## 10. Web Search

Ship two tools, `web_search` and `web_fetch`, behind a small provider interface. When a provider is rate-limited, switch to the next one, using the same logic as model fallback.

- **`web_search(query, max_results=8)`** → `{title, url, snippet}` list. Start with Exa and Tavily (API keys from env vars); use a model's built-in search when it has one.
- **`web_fetch(url, prompt?)`** → the page as Markdown, capped at \~20K tokens. With `prompt`, a small model reads the page and returns only the answer, which keeps raw pages out of context.
- **Failover:** on HTTP 429, pause that provider for `Retry-After` (default 60s) and use the next one.
- **Safety:** treat fetched text as untrusted data, never as instructions. Block `localhost` and private IPs.

**How others do it:** OpenCode supports five search providers with automatic failover when one is rate-limited ([OpenCode websearch](https://opencode.ai/v2/docs/websearch/)). Codex uses OpenAI's own search with domain allow-lists ([Codex web search](https://codex.danielvaughan.com/2026/05/09/codex-cli-web-search-configuration-cached-live-domain-allow-lists-prompt-injection-defence/)). Claude Code's `WebFetch` runs a small model over each page.

## 11. CLI Pipe Streaming

Add a headless mode, `app -p "<prompt>"`, that runs one task and exits. It's last because the desktop app is the main surface, but it's cheap to add and lets you script seats and test the harness in CI.

- **Stdin:** with a prompt arg, piped stdin becomes context (`git diff | app -p "review this"`); with no prompt, stdin is the prompt.
- **Streams:** stdout gets only the final answer; progress and tool calls go to stderr.
- **`--output-format stream-json`:** one JSON event per line (`turn.started`, `tool_call`, `message`, `turn.completed`, `error`), with usage and cost on the last one.
- **Headless permissions:** nothing prompts; anything that needs approval is denied. The original proposed 20-turn cap is superseded; current work is unlimited unless a per-seat limit is explicitly configured.
- **Exit codes:** `0` success, `1` failure, `3` turn limit hit.

**How others do it:** `codex exec` streams progress to stderr, prints the final message to stdout and emits JSONL events with `--json` ([Codex non-interactive](https://learn.chatgpt.com/docs/non-interactive-mode.md)). Claude Code uses `-p` with `--output-format stream-json`. `opencode run` accepts piped input ([OpenCode CLI](https://learnopencode.com/en/5-advanced/24-cli-automation)).

## 
