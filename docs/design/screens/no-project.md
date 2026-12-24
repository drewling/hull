# No project open
Job: "Open a project folder so Hull can show its work." The one state shown on Project Home, Inbox and Routines when no project is selected.
Primary action: **Open folder** (Cmd-O) opens the project-folder picker.

## Layout
```text
[folder]
No project open
Choose a folder to add a project.
[ Open folder  Cmd-O ]
(picker message, inline, error color)
Connect a provider   (ghost accent)
```
Uses the shared [empty state](../ia.md#shared-patterns), left aligned in the page column, with no card or illustration. Same copy, order and keys on all three screens. Connect a provider opens Settings.

## States
| State | What shows |
|---|---|
| Default | Title, line, Open folder, secondary action. |
| Loading | The normal loading screen, unchanged. |
| Load error | The normal load-error screen, unchanged. |
| Picker cancelled | Nothing changes. |
| Picker failed | Open folder stays available; the picker's message shows inline between it and the secondary action, in compact error type. Never a dialog or toast. |
| Project selected | Not this state. Inbox keeps its own per-tab empty states and Project Home its normal states. |

## Keys
Open folder takes focus once the state renders, unless the user already moved focus. Enter or Space activates it; Cmd-O opens the picker anywhere. Tab goes to the secondary action after any inline message.

Reference: [Gemini agent home](../references/mobbin/15-gemini-agent-home.webp), [Perplexity agent home](../references/mobbin/16-perplexity-agent-home.webp)
