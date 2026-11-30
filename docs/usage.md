# Using Hull

Hull is alpha software. This guide is organised by what you want to do.

## Development downloads

Successful main-branch Rust CI can publish an Apple Silicon prerelease for macOS 26 or later on the repository's Releases page, accessible to repository members. The release's `dev-<number>` tag and its source commit SHA identify the build; compare it with current main because builds may finish out of order. Failed or cancelled CI does not publish; check Actions for failures. Existing releases are not replaced. Downloads are signed with an Apple Development certificate, not Developer ID, and are not notarized; macOS Gatekeeper may block them. Only use macOS Privacy & Security controls to open a build you trust. Download the zip and checksum, verify SHA-256, and extract the app. Quit Hull before replacing it and back up data first: alpha schema changes can require a fresh data file, and you may need to sign in again. Release notes use the merged PR's `What changed` section when it contains New, Improved or Fixed bullets; otherwise they disclose that a plain-language summary is unavailable and link the exact commit change. There is no in-app updater.

## Start

1. Open a project folder (**Open folder**, ⌘O) and sign in to a provider in Settings.
2. Pick the project in the sidebar. Its page shows active work and what needs you.
3. Press ⌘K to find any seat, app action, command or skill.

![The command palette.](../assets/readme/palette.webp)

## Give work to a project

1. Choose a project, then press ⌘N or choose **Message lead**. With no project selected, ⌘N opens Hull chat.
2. Describe the task in the project lead chat. The lead chooses how to delegate it.
3. Choose **Run now** or **Schedule**, then send the message. For a schedule, the lead asks for missing details before creating a routine.

Select a seat in the sidebar to watch it work. A message sent mid-run is read on the seat's next turn.

## Answer what is blocking a seat

Open **Inbox** (⌘I). Rows are grouped by project. Select one to see the question and context, then answer. J and K move between rows. If a send outcome is unknown, Retry (R) is offered instead of a failure message.

![The Inbox.](../assets/readme/inbox.webp)

## Leave and come back

Turn on Away with the switch in the sidebar footer. While it is on, Hull can answer a seat's question for you once the question is confirmed ready; you can still answer questions waiting on you in the Inbox yourself. When you return, the briefing lists results, failures and anything still waiting.

Unattended work has no turn cap by default. To cap one seat, run `hull seat SEAT_ID turn-limit N`; after N tool rounds the seat makes one final reply without tools. Use `unlimited` or `default` to remove the cap.

## Run something on a schedule

Open **Routines**, choose **New routine**, then set a name, frequency, time, time zone and seat. A routine can also be one-time. Each row offers Run now, Pause or Resume, Edit and Delete. Routines run while Hull is open and the Mac is awake. Runs missed while it was closed are caught up once, within 24 hours.

## See what Hull has learned about you

Open **Settings > Learned** to see the global profile and its evidence, pause learning, or forget evidence.

## Review file changes
Use the local Git client or editor workspace diff for workspace-wide review, not per-tool Hull attribution. It may combine your and other agents' changes; non-Git folders may have no diff, and untracked or omitted files may be absent. Hull retains no snapshots, stages nothing, and uploads no file contents for this review.
## Use prompt commands and skills

Commands and skills from your project and user folders show up in ⌘K and as `/name` in the composer.

- Commands are Markdown files in `.agents/commands/` or `.claude/commands/` (project first, then user). The filename is the slash name. Optional frontmatter holds a `description`. Use `$ARGUMENTS` or `$1`, `$2` in the body.
- Skills live in `skills/<name>/SKILL.md` under `.agents/` or `.claude/`, with `name` and `description` frontmatter. Hull also ships `hull-team`, `hull-work` and `hull-questions`; their `hull:skill/` source identifies content built into the app and CLI. To update them, edit `crates/runtime/src/skills/hull-*.txt` and rebuild.
- Project skill definitions win over user ones, and user definitions win over Hull's built-in skills; collisions are shown. Built-in commands (`/clear`, `/compact`, `/help`, `/init`, `/model`) win over commands, which win over skills.

## Add hooks

Put `hooks.json` in the data directory or project root. Hull also reads the `hooks` section of `~/.claude/settings.json` and the project's `.claude/settings.json`, user files first. Events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`, `Stop`. Handlers are commands with an optional timeout (default 60 seconds, 1 second to 24 hours). Unsupported entries are ignored with a diagnostic.

```json
{ "hooks": { "PreToolUse": [ { "matcher": "project.write_file",
  "hooks": [ { "type": "command", "command": "echo ran", "timeout": 30 } ] } ] } }
```

## Add MCP servers

Open Settings > MCP servers to manage servers available to all seats. Choose **Add server**, enter a name and select Stdio or Streamable HTTP. For Stdio, supply a command and an absolute existing working directory; arguments are a JSON array and environment variables a JSON object. For HTTP, supply an endpoint and, if needed, headers as a JSON object. Enable the server for all seats if it should run, then choose **Save**. Saving an enabled server may start it and make its tools available to all seats.

Use a server's switch to enable or disable it, **Edit** to change its configuration, or **Remove** and confirm to remove it. Existing configuration values are not shown in the editor. Keep, replace or clear fields deliberately; changing transport requires clearing incompatible fields.

If Hull reports that a change was saved but refresh failed, restart Hull before changing MCP settings; do not repeat the saved change. If it reports that the change was not saved, restart before changing MCP settings. An import that was not saved needs a new preview.

To bring in an existing project configuration, choose **Import from project** and select a registered project. Review the preview before choosing **Import selected**. New entries are selected for import; identical and invalid entries are skipped. Name conflicts default to Skip; choose Rename or Replace explicitly, and confirm replacements. If the preview expires, refresh it and review your choices again. Import does not modify the project's `.mcp.json`; Hull does not automatically import or run project configurations. Confirming the import refreshes the registry and may start enabled servers.

## Turn on web search

Put `web-search.json` in the data directory with up to two providers in fallback order, each naming the environment variable that holds its key. Without the file Hull tries Exa then Tavily. A model with built-in search uses that first. Never put key values in the file.

```json
{ "providers": [ { "provider": "exa", "api_key_env": "EXA_API_KEY" },
  { "provider": "tavily", "api_key_env": "TAVILY_API_KEY" } ] }
```

## Use OpenRouter

Add a route with `provider` `openrouter`, `auth` `api_key` and the model ID exactly as OpenRouter lists it. Hull reads the key only from `OPENROUTER_API_KEY`. Prompts and tool schemas go to OpenRouter and the model's provider, so check their data handling first.

## Tune a slow provider

In `provider-routes.json`, a route's `connect_timeout_seconds` (default 10) and `stream_idle_timeout_seconds` (default 600, resets on every read) bound waiting. Set the idle value to `null` for models that stay silent a long time. Cancelling a run always works.

## Import an existing project folder

If the folder has `.hull/project.json`, Hull reads it: version 1, a project `id` and `name`, a `project_lead_seat_id`, and at least one seat whose `instructions` file is inside the folder. Referenced paths are project-relative, and symlinks are rejected. `pods` and `missions` are optional. Use stable UUIDs so re-imports match. Hull stores each referenced source path and content hash so later reads can confirm the authored instruction file has not changed. The manifest and each referenced file are limited to 1 MiB. Without the manifest the folder is an ordinary project.

## Where Hull keeps things

The data directory is `~/Library/Application Support/Hull`. The `hull` CLI uses `HULL_DATA_DIR` to pick another; the app does not read it, so for an app launched with `--data-dir PATH` set `HULL_DATA_DIR=PATH` for the CLI. For development or test isolation, `HULL_KEYCHAIN_SERVICE_SUFFIX` appends a suffix to every Hull-managed provider Keychain service; leave it unset to use the normal credentials. A suffixed service is separate and does not copy or delete credentials. During development the CLI also reads `OPENROUTER_API_KEY`, `EXA_API_KEY` and `TAVILY_API_KEY` from a repository `.env`; real environment values win.

## The hull CLI

The CLI and app share data.

- `hull auth login openai|anthropic [--route ID]`, `hull auth logout PROVIDER`, `hull auth status [--check]` (`--check` may show a Keychain prompt and sends no model request).
- `hull -p PROMPT` runs one prompt, prints the reply and saves the run. Add `-v` for tool calls or `--output-format stream-json`.
- `hull run` starts the headless runtime (Ctrl-C stops it; `--idle-after-seconds N` stops it when idle).
- `hull status`, `hull seats`, `hull projects` list state; add `--json`. In seat JSON, available projection fields use `{"Ok": value}`; unavailable fields use `{"Err": "unknown"}`, `{"Err": "unavailable"}` or `{"Err": "unsupported"}`.
- `hull seat SEAT_ID transcript` reads one page; pass `next_cursor` to `--cursor` for the next.
- `hull seat SEAT_ID send TEXT [--route ID] [--effort LEVEL] [--max-output-tokens N]`.
- `hull work create [--seat ID] [--project ID] PROMPT`, `hull work list [--project ID] [--after TASK_ID]`, `hull work status TASK_ID`, `hull work accept TASK_ID` to accept a completed result. Work lists return a bounded page and a continuation when more tasks remain.
- `hull inbox` lists decisions; `hull inbox answer DECISION OPTION [RESPONSE]` answers one.
- Settings > Voice (Download voice model) or `hull voice install` downloads the Parakeet v3 int8 dictation model (CC BY 4.0). It is never installed automatically.

## Related

[README](../README.md) for setup. [GOAL](../GOAL.md) for what Hull does.
