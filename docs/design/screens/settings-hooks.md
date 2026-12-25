# Settings > Hooks

Job: "Which hooks will run in this project, and why isn't mine loading?" Read-only list for one project; the actions are choosing the project and opening a source file.

## Layout
Page header "Hooks" and one line: "Commands Hull runs around seat activity in {project}. Hull reads these files again before each run." Groups follow the event order SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PreCompact, Stop; events with no hooks are not shown. The first row is "Project", "Project hooks are read from this folder.", with a select of the open projects. Each hook is a row in the shared Settings tool row: command (semibold), then one muted line "Matcher {matcher} · {file} ({user|project})", with "No matcher" when none and " · {n}s timeout" only when it differs from 60s. A ghost "Open" button at the right opens the source file in the default editor on click, without a prompt. Sources are the four files Hull reads: `hooks.json` in Hull's data folder, `~/.claude/settings.json`, and `hooks.json` and `.claude/settings.json` in the project folder (user ones first).

## States
| State | What shows |
|---|---|
| Duplicate skipped | The first hook keeps its row and gains a second muted line "Also in {file} ({scope}); it runs once." A duplicate has the same event, matcher and command. |
| Invalid file | A "Needs attention" group above the events, one row per file with the file name, the reason in the error colour, and Open. Reasons: "Isn't valid JSON, so none of its hooks are loaded.", "Hull couldn't read this file.", "Has no “hooks” section." Hooks from the other files still list. Ignored entries (unknown event, bad matcher, non-command handler, bad timeout) add a row with the file name and what was ignored. |
| Empty | "Nothing active" with "No hooks loaded for {project}", then "Where Hull looks" listing the four files, each with its folder and "Not found" or an Open button when it exists. |
| Loading, failure | Shared Settings treatment: a read failure shows Retry, never an empty list as success. |

The select starts on the project open when Settings was entered; from Hull chat it starts on the most recently opened one. Changing it changes this page only. Only when there are no projects at all does the page show the shared No project state with Open folder.

## Keys
Standard Settings navigation; the project select and each Open button is a Tab stop with a visible focus ring and activates with Enter or Space.
