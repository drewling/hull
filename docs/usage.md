# Using Hull

Hull is alpha software. Screens and workflows are still changing, so treat the details here as a guide to the current build rather than a promise that every path is complete.

## Everyday app use

1. Open a project folder and connect a provider before sending work.
2. Select the project in the sidebar to see its seats, active work and questions under **Needs you**. Select **Inbox** for questions across your work.
3. Choose **New work** or press **⌘N**. Describe the task, choose a project and either a seat or **Auto**, then select **Run now** or **Schedule**. Auto picks a seat when the work is accepted. If the composer reports that the model route is unavailable, check the seat's provider and model before sending.
4. Use **Answer** beside a question when a seat needs your input. Select a seat in the sidebar to inspect its work.

Press **⌘K** to find seats and actions. Sending, scheduling and answering questions have not yet been verified end to end in this build. The README images are captures from the shared dev app using demo or seeded data, not live model output or real project data. Inbox examples are seeded.

![The command palette showing the Settings action in a fresh app.](../assets/readme/palette.webp)

![The Inbox with seeded example questions and answer choices.](../assets/readme/inbox.webp)

## Project and runtime configuration

Hull reads user configuration from its data directory and project configuration from the active project folder. On macOS, the default data directory is `~/Library/Application Support/Hull`. The `hull` CLI accepts `HULL_DATA_DIR` to use another directory. The desktop app uses its platform default and does not currently read this override. Files below the data directory are user-wide. Project files are scoped to the project root.

### Hooks

Hull reads `hooks.json` from the data directory and project root, plus the supported `hooks` section of `~/.claude/settings.json` and the project's `.claude/settings.json`. It applies user files before project files. The supported events are `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact` and `Stop`. A matcher group can contain command handlers with an optional timeout in seconds. Unsupported events and handler types are ignored with diagnostics.

For example, a project `hooks.json` can contain:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "project.write_file",
        "hooks": [
          { "type": "command", "command": "printf '%s\\n' 'project.write_file hook ran'", "timeout": 30 }
        ]
      }
    ]
  }
}
```

The timeout defaults to 60 seconds and must be between 1 second and 24 hours.

### Web search

`web-search.json` belongs in the data directory. It lists up to two providers, in fallback order. Hull supports `exa` and `tavily`; each entry names the environment variable that holds its API key:

```json
{
  "providers": [
    { "provider": "exa", "api_key_env": "EXA_API_KEY" },
    { "provider": "tavily", "api_key_env": "TAVILY_API_KEY" }
  ]
}
```

Set those keys in the environment of the Hull process. If the file is absent, Hull uses the same Exa and Tavily defaults. Do not put API key values in this file.

### Project MCP servers

A project's `.mcp.json` uses an `mcpServers` object. Each named server is either a local `stdio` process or a Streamable HTTP server. `type` defaults to `stdio`:

```json
{
  "mcpServers": {
    "local-tools": {
      "type": "stdio",
      "command": "my-mcp-server",
      "args": ["--stdio"],
      "env": { "MODE": "local" }
    },
    "remote-tools": {
      "type": "http",
      "url": "https://mcp.example.com/tools"
    }
  }
}
```

HTTP entries may include one `authorization` header with a `Bearer` value. Hull does not expand host secrets such as `${OPENAI_API_KEY}` in `.mcp.json`; avoid committing credentials in project configuration.

### Importing a project folder

When importing a folder, Hull reads `.hull/project.json` if it exists. Version 1 requires a project ID and name, a lead seat ID, and at least one seat. The lead ID must match a seat, and each seat's `instructions` path must point to a file in the project folder. `pods` and `missions` are optional. Without this manifest, the folder can still be used as an ordinary project.

```json
{
  "version": 1,
  "project": { "id": "00000000-0000-4000-8000-000000000001", "name": "Example" },
  "project_lead_seat_id": "00000000-0000-4000-8000-000000000002",
  "seats": [
    {
      "id": "00000000-0000-4000-8000-000000000002",
      "name": "Lead",
      "role": "lead",
      "instructions": "roles/lead.md"
    }
  ]
}
```

Use stable UUIDs for project, seat, pod, mission and slice IDs so re-imports refer to the same definitions.

### Environment keys

- `HULL_DATA_DIR` selects the data directory for the `hull` CLI. The desktop app uses its platform default and does not currently read this override. On macOS, that default is `~/Library/Application Support/Hull`.
- `EXA_API_KEY` and `TAVILY_API_KEY` provide the optional web-search credentials named in `web-search.json`.
- `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN` disables the OpenAI sign-in-with-ChatGPT Keychain adapter when this variable is present, regardless of its value. Routes using `auth: "openai_siwc"` cannot retrieve Keychain credentials while it is set.

The `hull` CLI can also read `OPENROUTER_API_KEY`, `EXA_API_KEY` and `TAVILY_API_KEY` from a repository `.env` file during development. Inherited environment values take precedence. OpenRouter route setup is described below.

## Find actions, commands and skills

Press **⌘K** to open the command palette. Search for a seat, app action, project command or skill, then press Enter to select it. App actions show their keyboard shortcuts in the results. If the palette reports skipped definitions, check your command and skill files.

Project and user prompt commands and skills appear in the same searchable palette. They are also available by slash name in the new-work flow. Selecting a prompt command opens the composer and keeps any text you typed after the command name as its arguments.

Hull discovers prompt commands from these folders, in precedence order:

1. Project `.agents/commands/`
2. Project `.claude/commands/`
3. User `.agents/commands/`
4. User `.claude/commands/`

Each command is a Markdown file whose filename becomes its slash name, such as `review-diff.md` for `/review-diff`. Its body contains the instructions. Optional YAML frontmatter can provide a short `description` for palette search. Use `$ARGUMENTS` for all text after the command name, or `$1`, `$2` and so on for individual arguments.

Skills are discovered from the matching `skills` folders. Each skill lives in its own directory and uses a `SKILL.md` file with YAML frontmatter containing `name` and `description`, followed by the skill instructions. For example:

```text
.agents/skills/review/SKILL.md
```

```markdown
---
name: review
description: Review a change for correctness and regressions
---

Read the diff, identify actionable bugs, and explain their impact.
```

Project definitions take precedence over user definitions with the same name. Built-in slash commands include `/clear`, `/compact`, `/help`, `/init`, `/model` and `/undo`. Built-ins take precedence over custom commands, which take precedence over skills when names collide.

## Saved work plans

Seats can keep a structured work plan with steps and statuses. The plan is scoped to the seat, persists with Hull's stored project data, and is shown in the seat view. Project home can show the same saved plan for seats that have steps. Expand **Work plan** to review progress, and use **Refresh** to reload it. Empty, loading and failed reads are shown explicitly.

The plan is a record of steps within a seat's work, not a separate task queue. The seat updates its plan through the Runtime todo tool; the app currently presents and refreshes the saved projection.

## Provider stream liveness

Each route in `provider-routes.json` has a `connect_timeout_seconds` setting, defaulting to 10 seconds, and a `stream_idle_timeout_seconds` setting, defaulting to 600 seconds. Connection timeout values must be positive. These are Hull transport policies, not provider guarantees about how long model thinking takes. The connection timeout applies only while establishing the connection. The idle timeout is not a total response deadline: it resets after each successful network read. If a route needs to support longer quiet periods without provider keepalives, set the idle timeout to `null` to disable only that route's idle read timeout. Explicit run cancellation remains active.

Provider streaming behavior is not a promise of periodic activity. Anthropic documents that streams may include any number of `ping` events, while OpenAI documents the Responses SSE event flow. See the [Anthropic streaming docs](https://platform.claude.com/docs/en/build-with-claude/streaming) and [OpenAI streaming docs](https://developers.openai.com/api/docs/guides/streaming-responses), checked 2026-10-26.

## OpenRouter routes

An OpenRouter route reuses Hull's OpenAI Responses adapter and accepts only the official `https://openrouter.ai/api/v1` endpoint. Set `provider` to `openrouter`, `auth` to `api_key`, and use the model ID exactly as OpenRouter specifies, including its namespace and any variant suffix. Hull reads the key only from `OPENROUTER_API_KEY`; keep it out of route files. OpenRouter routes do not claim exact input-token counts, so features requiring that count may report the capability as unavailable.

OpenRouter routes can send prompts and tool schemas to OpenRouter and the selected model provider. Check the selected provider's data handling before sending any sensitive material. A local fixture validates the Responses tool-call loop without making external requests.

## Project shell and background commands

The Runtime provides a project-scoped shell tool for seat work. Commands run from the active project's checked root. A command can run in the foreground, or start in the background and return a task handle. The seat can use that handle to read bounded output and status, or cancel the job. Completed commands report their output and exit status.

Background jobs belong to the active run. Hull cleans up owned processes when that run ends, and does not blindly restart a job after app restart. If a handle is no longer available, the result is reported as unavailable or uncertain rather than as a successful completion. The Runtime shell tool remains available to seat work.

## Away mode and unattended work

The Away switch and return briefing are still in progress and have not received end-to-end app acceptance. Do not treat Away mode as a finished user workflow in this pre-alpha build.

Unattended Runtime work is **unlimited by default**. To opt a seat into a cap, run `hull seat SEAT_ID turn-limit N`; after that many tool rounds, Runtime makes one final model response with tools disabled. Use `hull seat SEAT_ID turn-limit unlimited` to explicitly disable a saved cap, or `hull seat SEAT_ID turn-limit default` to clear the setting and return to the unlimited default. Interactive user-to-seat messages are unlimited regardless of this setting. Other autonomy guardrails and the complete Away flow are still being validated.

## The `hull` CLI

The CLI and desktop app use the same Hull data by default. On macOS, the default data directory is `~/Library/Application Support/Hull`. Set `HULL_DATA_DIR` to use another directory for CLI commands. The desktop app does not read that environment variable. If you launched the app with `--data-dir PATH`, set `HULL_DATA_DIR=PATH` for the CLI to use that same scratch data.

- `hull auth login openai` or `hull auth login anthropic` starts sign-in for a configured provider. Add `--route ID` when that provider has more than one route. `hull auth logout PROVIDER [--route ID]` signs out of a route.
- `hull auth status` reports local credential-reference metadata. `hull auth status --check` reads the saved OAuth session from macOS Keychain and may trigger a Keychain authorization prompt. Neither command sends a model request or verifies provider connectivity.
- `hull -p PROMPT` runs one prompt through the default provider route, prints the response, and saves the run and transcript in Hull's data. This can create a CLI seat. Add `-v` to include tool calls, or `--output-format stream-json` for structured streaming events. For example: `hull -p "hi"`.
- `hull run` starts the headless runtime. Press Ctrl-C in that terminal to stop it. `--idle-after-seconds N` sets an optional idle stop.
- `hull status`, `hull seats` and `hull projects` list state. Add `--json` for machine-readable output.
- `hull seat SEAT_ID transcript` reads one page from the active run or latest run, not the seat's full history. Pass the returned `next_cursor` unchanged with `--cursor` to read the next page.
- `hull seat SEAT_ID send TEXT` sends a message. Optional flags include `--route ID`, `--source FILE`, `--effort LEVEL` and `--max-output-tokens N`. `hull seat SEAT_ID send /undo` rolls back the seat's latest retained project-file changes. `hull seat SEAT_ID turn-limit N|unlimited|default` changes its unattended turn limit.
- `hull work create [--seat ID] [--project ID] PROMPT`, `hull work list` and `hull work status TASK_ID` manage work.
- `hull inbox` lists decisions. `hull inbox answer DECISION OPTION [RESPONSE]` answers one.
- `hull voice install` explicitly downloads the Parakeet v3 int8 dictation model (CC BY 4.0). Hull does not install this model automatically.

## Related

- [README](../README.md) for setup and current project status.
- [Autonomy progress](../missions/hull-v1/slices/07-autonomy/PROGRESS.md) for current behavior and acceptance gaps.
