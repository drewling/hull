# Settings > Hooks

Job: "Which hooks will run in this project, and why isn't mine loading?" Read-only list for one project; the actions are choosing the project and opening a source file.

## Layout
Page header "Hooks" and one line: "Commands Hull runs around seat activity. Hull reads these files again before each run." One list, in the event order SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PreCompact, Stop. The first row is "Project", "Project hooks are read from this folder.", with a select of the open projects. Each hook is a shared Settings row: the command in the regular code font, shortened in the middle when long (the full command is its tooltip), then one muted line "{event} · Matcher {matcher} · {file} ({user|project})", with "No matcher" when none and " · {n}s timeout" only when it differs from the event's default (600s, 30s for a message), and " · If {rule}" for an `if` rule. An exec-form hook shows its arguments after the command. Hook rows have no button.

Below the list, "Where Hull looks" names each file once, with its folder and "Not found" or an Open button that opens it in the default editor on click, without a prompt. A file that is under "Needs attention" is not listed twice. Sources are the five files Hull reads: `hooks.json` in Hull's data folder, `~/.claude/settings.json`, and `hooks.json`, `.claude/settings.json` and `.claude/settings.local.json` in the project folder (user ones first).

## States
| State | What shows |
|---|---|
| Duplicate skipped | The first hook keeps its row and gains a second muted line "Also in {file} ({scope}); it runs once." A duplicate has the same event, matcher, command, arguments and `if` rule. |
| Never runs | A warning-colour line on the hook: "Never runs: nothing in Hull matches “{matcher or rule}”." |
| Turned off | `disableAllHooks` puts a warning-colour line on every hook: "Off: disableAllHooks is set in {file} ({scope})." |
| Invalid file | A "Needs attention" group above the list, one row per file with the file name, the reason in the error colour, and Open. Reasons: "Isn't valid JSON, so none of its hooks are loaded.", "Hull couldn't read this file.", "Has no “hooks” section." Hooks from the other files still list. Ignored entries (unknown event, bad matcher, non-command handler, bad timeout) add a row with the file name and what was ignored. |
| Empty | "Nothing active" with "No hooks loaded for {project}", then "Where Hull looks". |
| Loading, failure | Shared Settings treatment: a read failure shows Retry, never an empty list as success. |

The select starts on the project open when Settings was entered; from Hull chat it starts on the most recently opened one. Changing it changes this page only. Only when there are no projects at all does the page show the shared No project state with Open folder.

## Keys
Standard Settings navigation; the project select and each Open button is a Tab stop with a visible focus ring and activates with Enter or Space.
