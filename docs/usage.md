# Using Hull

Hull is alpha software. [README](../README.md) covers setup, source builds and releases. [GOAL](../GOAL.md) lists capabilities.

Open a project folder (**Open folder**, ⌘O), then sign in to a provider in Settings. Select a project in the sidebar. ⌘K finds seats, app actions, commands and skills.

## Work and answers

Choose a project and press ⌘N or **Message lead**, describe the task, choose **Run now** or **Schedule**, then send. With no project selected, ⌘N opens Hull chat. Select a seat to watch it. Mid-run messages reach its next turn.

Open **Inbox** (⌘I), select a question and answer; J/K move between rows. When a send outcome is unknown, Retry (R) is offered. Away enables autonomous answers to confirmed-ready questions while keeping manual answers available. On return, the briefing shows results, failures and waiting work.

Unattended work has no default turn cap. `hull seat SEAT_ID turn-limit N` limits a seat to N tool rounds and one final reply without tools; `unlimited` or `default` removes the cap.

## Routines, learning and files

In **Routines**, create a one-off or recurring task with name, time, time zone and seat. Run now, Pause/Resume, Edit and Delete are available. Routines run while Hull is open and the Mac awake. A missed run can catch up once within 24 hours.

**Settings → Learned** shows the preferences Hull has learned and the evidence behind them. You can correct the profile, pause learning or forget an item. Review file changes in your editor or Git client. Use your own version history to undo edits.

## Commands, skills and hooks

Commands and skills appear in ⌘K and as `/name` in the composer. Commands are Markdown in project or user `.agents/commands/` or `.claude/commands/`. The filename is the slash name. Optional frontmatter provides `description`, and bodies accept `$ARGUMENTS` or `$1`, `$2`. Skills use `skills/<name>/SKILL.md` under `.agents/` or `.claude/`, with `name` and `description` frontmatter. Project skills beat user skills, which beat Hull's built-ins. Built-in commands (`/clear`, `/compact`, `/help`, `/init`, `/model`) beat commands, then skills. Collisions are shown.

Place `hooks.json` in the data directory or project root, or use `hooks` in user/project `.claude/settings.json` (user first). Events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`, `Stop`. A command's timeout defaults to 60 seconds (range 1 second to 24 hours); unsupported entries produce a diagnostic.

```json
{ "hooks": { "PreToolUse": [ { "matcher": "project.write_file",
  "hooks": [ { "type": "command", "command": "echo ran", "timeout": 30 } ] } ] } }
```

## MCP servers

Open **Settings → MCP servers → Add server**. Enter a name and choose **Command** for a local stdio server or **URL** for a Streamable HTTP endpoint. Add the server, then enable it in the list. Enabled servers can start for all seats. HTTP servers that need OAuth offer **Sign in**.

Use **Edit in mcp.json** for arguments, working directories, environment variables or HTTP headers. It opens the app-wide configuration in your data directory. Keep sensitive values private. If Hull reports a saved change that it could not refresh, restart before trying another change.

## Providers and search

For OpenRouter use `provider` `openrouter`, `auth` `api_key` and its exact model ID; Hull reads `OPENROUTER_API_KEY`. Prompts and tool schemas go to OpenRouter and the model provider, so review their data handling. In `provider-routes.json`, `connect_timeout_seconds` defaults to 10 and `stream_idle_timeout_seconds` to 600, resetting on each read; `null` permits long silence. Runs remain cancellable.

`web-search.json` in the data directory can name up to two providers and their key environment variables in fallback order. Without it, Hull tries Exa then Tavily; model-native search goes first. Never put key values in the file.

```json
{ "providers": [ { "provider": "exa", "api_key_env": "EXA_API_KEY" },
  { "provider": "tavily", "api_key_env": "TAVILY_API_KEY" } ] }
```

## Project import and data

An optional `.hull/project.json` version 1 can provide stable project `id`, `name`, `project_lead_seat_id` and at least one seat with an `instructions` file inside the folder. Paths are project-relative; symlinks are rejected. Use stable UUIDs so re-imports match. `pods` and `missions` are optional. Source paths and content hashes are stored for later verification; manifest and referenced files are limited to 1 MiB each. Without it the folder is an ordinary project.

The default data directory is `~/Library/Application Support/Hull`. The CLI uses `HULL_DATA_DIR`; the app uses `--data-dir PATH`, so set both when sharing a nondefault directory. Provider API keys and sign-ins live in `credentials.json` inside the data directory (mode 0600), so a separate data directory is a separate set of credentials. The CLI also reads `OPENROUTER_API_KEY`, `EXA_API_KEY` and `TAVILY_API_KEY` from a repository `.env` in development; real environment values win.

## CLI

Quit the desktop app before running a CLI command against its data. One process at a time can own the store. Use a separate `HULL_DATA_DIR` for an independent CLI session.

- `hull auth login openai|anthropic [--route ID]`, `hull auth logout PROVIDER`, `hull auth status [--check]`: the check reads the saved session and sends no model request.
- `hull -p PROMPT` runs and saves a prompt; `-v` shows tools and `--output-format stream-json` streams JSON. `hull run` starts the headless runtime; Ctrl-C stops it, or use `--idle-after-seconds N`.
- `hull status`, `hull seats`, `hull projects` list state; add `--json`. Seat projection fields use `{"Ok": value}` or `{"Err": "unknown"|"unavailable"|"unsupported"}`.
- `hull seat SEAT_ID transcript` reads one page; pass `next_cursor` to `--cursor`. `hull seat SEAT_ID send TEXT [--route ID] [--effort LEVEL] [--max-output-tokens N]` sends.
- `hull work create [--seat ID] [--project ID] PROMPT`, `hull work list [--project ID] [--after TASK_ID]`, `hull work status TASK_ID`, `hull work accept TASK_ID` manage work; list is paged.
- `hull inbox` lists decisions; `hull inbox answer DECISION OPTION [RESPONSE]` answers.
- **Settings > Voice** or `hull voice install` downloads the Parakeet v3 int8 dictation model (CC BY 4.0); it is never installed automatically.
