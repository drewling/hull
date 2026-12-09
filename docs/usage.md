# Using Hull

Hull is alpha software. See [README](../README.md) for setup and [GOAL](../GOAL.md) for capabilities.

## Download and start

Each release on the repository Releases page is an Apple Silicon app for macOS 26 or later, with its changes from [CHANGELOG.md](../CHANGELOG.md). Builds use an Apple Development certificate and are not notarized; use macOS Privacy & Security only for a build you trust. Hull checks for a newer release at launch and from About > Check for updates, then downloads it, verifies the checksum and signature, and restarts into it once agents are idle. Release builds only: a build from source never updates, and an app opened straight from Downloads must be moved to Applications first. To install by hand, download the zip and `SHA256SUMS.txt`, verify the checksum, then extract. Quit Hull and back up data before replacing it. When a release changes how Hull stores data, its notes say so: on first launch Hull saves the old data as a backup and starts with a fresh database.

Open a project folder (**Open folder**, ⌘O), then sign in to a provider in Settings. Select a project in the sidebar. ⌘K finds seats, app actions, commands and skills.

## Work and answers

Choose a project and press ⌘N or **Message lead**, describe the task, choose **Run now** or **Schedule**, then send. With no project selected, ⌘N opens Hull chat. The lead delegates; a schedule prompts for missing details. Select a seat to watch it; mid-run messages reach its next turn.

Open **Inbox** (⌘I), select a question and answer; J/K move between rows. When a send outcome is unknown, Retry (R) is offered. Away enables autonomous answers to confirmed-ready questions while keeping manual answers available. On return, the briefing shows results, failures and waiting work.

Unattended work has no default turn cap. `hull seat SEAT_ID turn-limit N` limits a seat to N tool rounds and one final reply without tools; `unlimited` or `default` removes the cap.

## Routines, learning and files

In **Routines**, create a one-off or recurring task with name, time, time zone and seat. Run now, Pause/Resume, Edit and Delete are available. Routines run while Hull is open and the Mac awake; missed runs catch up once within 24 hours.

**Settings > Learned** shows the global profile and evidence; pause learning or forget evidence there. Review workspace changes in your Git client or editor, not as per-tool Hull attribution: diffs may combine user/agent changes or omit untracked files, and non-Git folders may have none. Hull keeps no snapshots, stages nothing and uploads no contents for review.

## Commands, skills and hooks

Commands and skills appear in ⌘K and as `/name` in the composer. Commands are Markdown in project or user `.agents/commands/` or `.claude/commands/`; filename is the slash name, optional frontmatter provides `description`, and bodies accept `$ARGUMENTS` or `$1`, `$2`. Skills use `skills/<name>/SKILL.md` under `.agents/` or `.claude/`, with `name` and `description` frontmatter. Project skills beat user skills, which beat Hull's built-ins; built-in commands (`/clear`, `/compact`, `/help`, `/init`, `/model`) beat commands, then skills. Collisions are shown. Built-in `hull-team`, `hull-work`, `hull-questions`, `hull-app` use `hull:skill/`; edit `crates/runtime/src/skills/hull-*.txt` and rebuild to change them.

Place `hooks.json` in the data directory or project root, or use `hooks` in user/project `.claude/settings.json` (user first). Events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`, `Stop`. A command's timeout defaults to 60 seconds (range 1 second to 24 hours); unsupported entries produce a diagnostic.

Use Windows PowerShell syntax for command hooks on Windows and `/bin/sh` syntax on macOS. Hull passes the hook event as UTF-8 JSON on standard input.

```json
{ "hooks": { "PreToolUse": [ { "matcher": "project.write_file",
  "hooks": [ { "type": "command", "command": "echo ran", "timeout": 30 } ] } ] } }
```

## MCP servers

In **Settings > MCP servers**, add a name and Stdio or Streamable HTTP. Stdio needs a command and existing absolute working directory; arguments are a JSON array and environment variables a JSON object. HTTP needs an endpoint and optional JSON headers. Enable for all seats if appropriate, then Save; enabled servers may start immediately. Use the switch, Edit or Remove to manage a server. Stored values are not displayed; deliberately keep, replace or clear them, and clear incompatible fields on transport changes.

If a saved change cannot refresh, restart before further changes; do not repeat the saved change. If a change was not saved, restart first; an unsaved import needs a new preview. **Import from project** previews a registered project's configuration: new entries are selected, identical/invalid entries skipped, conflicts default to Skip. Explicitly choose Rename or Replace and confirm replacements; refresh an expired preview. Import does not change or automatically run the project's `.mcp.json`; confirming refreshes the registry and may start enabled servers.

## Providers and search

For OpenRouter use `provider` `openrouter`, `auth` `api_key` and its exact model ID; Hull reads `OPENROUTER_API_KEY`. Prompts and tool schemas go to OpenRouter and the model provider, so review their data handling. In `provider-routes.json`, `connect_timeout_seconds` defaults to 10 and `stream_idle_timeout_seconds` to 600, resetting on each read; `null` permits long silence. Runs remain cancellable.

`web_search` uses the model's own search first, then any key added in **Settings > Tools** (Firecrawl, Exa, Parallel, Tavily, in that order), then Firecrawl's free keyless tier, which is rate limited per IP address and refuses VPN and proxy addresses. Keys are saved in `credentials.json`; `FIRECRAWL_API_KEY`, `EXA_API_KEY`, `PARALLEL_API_KEY` and `TAVILY_API_KEY` work too. A saved key applies to the next search.

## Code mode, computer use and browser use

MCP tools are not offered to the model directly. `code_mode` lists each one as a short signature, and the model calls them from JavaScript as `await tools.get_screen_size({})`, so it can chain calls and keep only what it needs from the results. An `mcp.json` server can limit the tools it offers with `"tools": ["name", "prefix*", "!left_out*"]`.

Hull has two built-in MCP servers: `computer-use` for native apps and `browser-use` for its `browser_*`, `get_browser_state` and `page` tools. Both run the [Cua Driver](https://github.com/trycua/cua/tree/main/libs/cua-driver) that ships inside Hull.app, in embedded mode with Cua's telemetry off, so macOS asks for Accessibility and Screen Recording in Hull's name and lists only Hull in System Settings. Hull asks when computer use is on; turn it off in Settings > MCP to stop asking. Hull also downloads Cua Perception (the driver's signed, AGPL-licensed screenshot parser behind `parse_visual_regions`) once, in the background; the driver verifies its signature before installing it. An `mcp.json` entry with the same name and its own `command` or `url` replaces a built-in; the Settings switch saves only `{"enabled": false}`. Development builds get the driver with `scripts/macos/fetch-cua-driver target/debug`.

Windows preview bundles include Cua Driver in the `cua-driver` folder beside Hull. The MCP switches work independently. The browser server provides `browser_list_windows`, `browser_start_session`, and `browser_end_session` so it can find and close its own isolated Chrome or Edge session with computer-use switched off. The bundled driver runs without telemetry or automatic update checks in the current interactive Windows session.

## Project import and data

An optional `.hull/project.json` version 1 can provide stable project `id`, `name`, `project_lead_seat_id` and at least one seat with an `instructions` file inside the folder. Paths are project-relative; symlinks are rejected. Use stable UUIDs so re-imports match. `pods` and `missions` are optional. Source paths and content hashes are stored for later verification; manifest and referenced files are limited to 1 MiB each. Without it the folder is an ordinary project.

The default data directory is `~/Library/Application Support/Hull`. The CLI uses `HULL_DATA_DIR`; the app uses `--data-dir PATH`, so set both when sharing a nondefault directory. Provider API keys and sign-ins live in `credentials.json` inside the data directory (mode 0600), so a separate data directory is a separate set of credentials. The CLI also reads `OPENROUTER_API_KEY` and the web search keys above from a repository `.env` in development; real environment values win.

## CLI

App and CLI share data. With Hull open, status, seat, work, inbox and project commands run inside the app through `hull.sock` in the data directory, so changes appear in the app at once; with Hull closed they run standalone. `hull -p` sends its prompt (stdin included) to the app's CLI seat and prints the answer in the terminal; once the app has it, a lost connection never resubmits it, and Ctrl-C stops that run only. `hull run`, `auth` and `voice install` always run in the terminal and need Hull closed (or another `HULL_DATA_DIR`). The app bundles the command at `Hull.app/Contents/MacOS/hull`.

- `hull auth login openai|anthropic [--route ID]`, `hull auth logout PROVIDER`, `hull auth status [--check]`: the check reads the saved session and sends no model request.
- `hull -p PROMPT` runs and saves a prompt; `-v` shows tools and `--output-format stream-json` streams JSON. `hull run` starts the headless runtime; Ctrl-C stops it, or use `--idle-after-seconds N`.
- `hull status`, `hull seats`, `hull projects` list state; add `--json`. Seat projection fields use `{"Ok": value}` or `{"Err": "unknown"|"unavailable"|"unsupported"}`.
- `hull seat SEAT_ID transcript` reads one page; pass `next_cursor` to `--cursor`. `hull seat SEAT_ID send TEXT [--route ID] [--effort LEVEL] [--max-output-tokens N]` sends.
- `hull work create [--seat ID] [--project ID] PROMPT`, `hull work list [--project ID] [--after TASK_ID]`, `hull work status TASK_ID`, `hull work accept TASK_ID` manage work; list is paged. `hull work wait TASK_ID` blocks until the work completes and prints it (with `--json`, including `result`); it exits nonzero with the reason if the work is cancelled, blocked or its run fails, and Ctrl-C only stops waiting.
- `hull inbox` lists decisions; `hull inbox answer DECISION OPTION [RESPONSE]` answers.
- **Settings > Voice** or `hull voice install` downloads the Parakeet v3 int8 dictation model (CC BY 4.0); it is never installed automatically.
