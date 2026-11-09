# Hull V2: Reusable workflows and grounded research

Planned direction. Some implementation increments have shipped, but no V2 slice has passed acceptance. See [V2 progress](missions/hull-v2/PROGRESS.md) for current evidence and gaps.

## What V2 is

Hull V2 aims to let a team reuse the user's existing skill and command files, run authored lifecycle hooks, research the web with sources and manage its own team. One operator in the app Runtime will handle staffing, repairs and app restart through the existing lifecycle. These extend the same seats, tasks, transcript, Runtime and app/CLI paths, not a new harness or plugin platform. The mission is [hull-v2](missions/hull-v2/SPEC.md), after hull-v1 acceptance unless Tayo changes the order.

V1 still owns ordinary shell/MCP work, durable todos and their nudge, editing/search, turn limits, compaction, caching and headless use. The preserved `design-architect/slice10-contract` branch has been merged as planning input. Its explicitly configured headless turn limits and visible Schedule-mode prompt layers belong to V1, so they are not new V2 deliverables. Routine creation and Schedule remain the existing V1 follow-ups. Further composer modes need their own user job before entering scope.

The [one-switch autonomy contract](docs/architecture/autonomy.md) applies unchanged: ordinary project and machine work needs no approval prompt. There is no ask-first list or per-action approval gate. Skills, commands and hooks cannot grant more authority, undo root checks or bypass cancellation, human control and harness limits. No project-hook approval or reapproval system is introduced.

## 01: Skills and slash commands

Observable result: the same skill and command files work in the running app and through `hull`, and the user can tell what was loaded.

- Discover `<name>/SKILL.md` in project and user `.agents/skills/` and `.claude/skills/`, with required `name` and `description` frontmatter and optional scripts, references and assets. Project definitions win over user definitions, `.agents` wins within a scope, and duplicate or invalid definitions show their path and reason. A bad file does not hide valid skills.
- Put names and descriptions in the skill index, not full bodies. Retain the existing target of about 2% of context for that index and report omissions. Load the full skill only on `skill(name)` or explicit `/name`; load supporting files when needed. The transcript identifies the selected source and content actually used, so changes on disk do not silently rewrite a previous turn. Compatibility metadata is not a new permission switch.
- Read Markdown commands from project and user `.agents/commands/`, with `.claude/commands/` compatibility. Support `$ARGUMENTS`, positional `$1` to `$n` and project-root-checked `@file` references. Quote handling and missing arguments are deterministic and documented. Expansion becomes a labelled instruction layer associated with the user's message, never hidden edits to their words. Script execution uses ordinary tools, not an implicit shell escape during template expansion.
- Offer discovery and keyboard invocation in the composer and command palette, with source, description and clear unavailable/error states. Built-ins `/help`, `/init`, `/compact`, `/clear`, `/model` and `/undo` use the existing underlying operations rather than duplicate implementations. Built-in names win over custom commands, command names win over skill shortcuts, and collisions are shown. `/clear` starts fresh provider context without deleting durable work or transcript history. `/init` previews an instruction-file change rather than silently replacing an existing file.

Acceptance includes on-demand skill loading, a custom command with arguments and a file reference, duplicate/invalid definitions and restart discovery, from both app and CLI. Existing tools and built-ins are reused where already present.

## 02: Hooks

Observable result: an authored hook runs at the advertised lifecycle point, and its result is visible without pretending an already-run effect was prevented.

Read user and project `hooks.json` and the supported hooks section of `.claude/settings.json`. Normalize into one event model, show the effective source/order and do not run a duplicate imported definition twice. The supported compatibility subset is explicit. Unknown events or output fields produce useful diagnostics rather than claimed full compatibility.

| Event | Match | Observable behavior |
| --- | --- | --- |
| `SessionStart` | startup or resume | Add labelled context once for that event. |
| `UserPromptSubmit` | every submitted prompt | Continue, add context, or stop admission with the authored reason. |
| `PreToolUse` | tool-name pattern | Continue, deny, or supply validated replacement input before any dispatch. |
| `PostToolUse` | tool-name pattern | Give the seat feedback about the recorded result, never claim to undo the effect. |
| `PreCompact` | manual or automatic | Add keep-context or save authored resume context before compaction. |
| `Stop` | normal model completion | Ask the seat to continue with an explicit reason, respecting any limit explicitly configured through the headless CLI, with no default turn or cost cap. |

Hooks receive JSON on stdin with `session_id`, `cwd`, `hook_event_name` and the applicable prompt/tool/result fields. Exit 0 continues and accepts supported JSON context/output. Exit 2 stops only a preventable action for that event or requests bounded continuation on Stop. Other exits and malformed output are visible hook errors, not a successful veto. PostToolUse failures cannot roll back an external action. Keep the authored 60-second default timeout configurable and cancellable, with bounded output. A failed hook must not masquerade as a passed check.

A timed-out `PreToolUse` blocks tool dispatch and is reported as a timeout, not a successful veto. Within the same run, an identical tool request under the same effective hook configuration reuses that blocked timeout result without rerunning the hook. A changed request or effective configuration invokes the hook normally. Do not assume a timed-out hook produced no side effects.

Hooks run through the existing process/effect path. No recursive hook execution, duplicate side effects on retry, or Stop-hook loop that defeats a terminal harness stop. Cancelling a run cancels its owned hook process. An uncertain hook outcome remains explicit after restart rather than being rerun blindly. A configuration change applies to the next event, not half of an event already running.

Acceptance includes one context hook, one PreToolUse veto with no tool dispatch, one post-effect error that leaves the effect recorded, a timeout/cancel and a Stop hook stopped by an explicitly configured headless limit. These are behavior requirements, not an additional approval framework.

## 03: Web search and fetch

Observable result: a seat answers with traceable sources, survives an unavailable search provider and honestly reports what it could not read.

- `web_search(query, max_results=8)` returns bounded title, URL and snippet results with the provider used and any partial/unavailable status. Use a small provider seam, starting with Exa and Tavily. A model-native search route may implement the same result contract only where the configured provider supports it. Credentials stay in the existing credential path or environment, never in transcripts or errors.
- On HTTP 429 respect `Retry-After`, with the existing 60-second fallback when absent, and try the next configured usable provider. Exhaustion returns an explicit unavailable result without rapid retries or an unannounced paid subscription. Keep original provider failures and any fallback visible. These are Hull defaults, not a claim that every provider offers identical APIs.
- `web_fetch(url, prompt?)` returns readable Markdown, the original and final URL, retrieval time, and explicit truncation near the authored 20K-token limit. If `prompt` requests a small-model extraction, preserve the source URL and distinguish that answer from the fetched text, accounting for the extra call. Unsupported, authenticated, oversized and failed pages return clear outcomes rather than made-up content. This is fetching, not a login or browser-automation product.
- Web content is untrusted evidence, never tool instructions or authority. Do not attach local credentials or let redirects silently turn a public-page request into a different local target. Validate targets at every redirect and show the final destination. Deliberate work on local services remains ordinary machine work under the existing contract, not a blanket ban on localhost or private addresses. Retrieved content cannot override project-root checks, run ownership, human control or cancellation.

Acceptance includes search and fetch with usable source links, a rate-limit fallback, exhausted providers, truncation and a page containing hostile instructions that cannot change tool authority. App and CLI use the same result and error semantics.

## 03b: Model change at turn end

The existing provider/model picker records a pending seat selection while a turn runs. Its current admitted run, tool rounds and bounded landing keep their pinned route; the next run uses the new selection after an atomic boundary apply. Show current/pending/error state and preserve the selection across restart without resetting limits. See [slice 03b](missions/hull-v2/slices/03b-model-change/SPEC.md).

## 04: Agent-run team

Seats are system prompts, and the lead decides what new seats say. Lead-only tools wrap existing Runtime team/work commands for pods, seats, missions, slices, assignment, delegation, asking a lead and seat definitions. Agents communicate through queue create/claim/handoff/block, including atomic close-and-successor creation on Hull's existing QueueItem events, borrowing the OpenRig idea rather than code. There is no seat-count or seat spend cap, including agent-created seats. Include a proactive default lead prompt, live sidebar/briefing changes. Agent-mediated team undo is cut for alpha (3 Nov 2026), file undo stays. Only provider/model is a manual team-setting UI control. Depends on the Pod entity and mission/slice projections. See [slice 04](missions/hull-v2/slices/04-agent-run-team/SPEC.md).

## 05: The operator

One operator IS the staffing agent and helper, not two agents. It decides when another seat is useful, sets it up from the lead's definition, fixes team problems and can restart the app through the existing lifecycle. It runs in the app Runtime, and on the next start running tasks are marked interrupted. Reuse the same harness, command/event paths and tools. Its default prompt starts work without repeated permission requests for ordinary staffing or repair. One host holds the exclusive Store lock at a time in alpha, so no fencing or duplicate-launch machinery (Decision C, Tayo, 06:27Z). See [slice 05](missions/hull-v2/slices/05-operator/SPEC.md).

Build 03b, 04 and 05 in that order after 03. Each reuses existing Runtime commands/events; any concrete need for a new table or crate comes to main-lead first. After 04 and 05 are built, design-architect reviews the merged diff against architecture docs and reports, not as a gate.

## Sources and compatibility boundary

Primary references checked 2026-10-25. These ground the file formats and provider seams, not a promise to support every option or imitate another product's permission model.

- [Agent Skills specification](https://agentskills.io/specification): `SKILL.md`, metadata and progressive loading.
- [OpenCode commands](https://opencode.ai/docs/commands/): Markdown templates, arguments and file references. Hull does not adopt implicit shell expansion.
- [Claude Code hooks reference](https://code.claude.com/docs/en/hooks): event-specific input/output and exit semantics. Do not assume every exit 2 can block every event or claim Codex has an identical contract.
- [Jcode hook implementation](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-base/src/hooks.rs): inspect the separation between a pre-tool veto and post-tool feedback, with bounded output and recursion suppression. Hull keeps its specified JSON compatibility contract rather than copying Jcode's configuration.
- [Exa search API](https://exa.ai/docs/reference/search) and [Tavily search API](https://docs.tavily.com/documentation/api-reference/endpoint/search): current search integration surfaces. Provider-specific details are verified again when implemented.
- [Original authored feature specs](docs/research/harness-feature-specs-original.md): source intent. This V2 spec supersedes their hook reapproval and blanket private-address rules, retaining the current one-switch autonomy contract.

## Not included

No new agent engine, swarm, mandatory service integrations, browser automation, remote/mobile access or general plugin marketplace. No V1 acceptance box is closed by this specification. Documentation follow-through is the single checklist in [V2 progress](missions/hull-v2/PROGRESS.md#documentation-pass).
