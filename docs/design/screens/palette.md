# Command palette
Job: "Do anything from the keyboard." A centred panel over a scrim that searches seats, commands and prompt commands; shortcuts are in [settings-shortcuts.md](settings-shortcuts.md).
Primary action: Enter runs the selected row; Cmd-K opens the palette.

## Layout
```text
+----------------------------------------+
| (search) Search seats and actions [Esc]|
|----------------------------------------|
| icon  Name                    [shortcut]|
| icon  Muted command  (reason as 2nd line)|
| ...                  (scrolls in panel) |
|----------------------------------------|
| {n} results                [Enter: Run]|
+----------------------------------------+
```
First result is selected on open and after each keystroke. Enter chip reads Run, Open, Use, Retry, Details, Hide or Unavailable. Seats, commands and prompt commands share one row style.

## States
| State | What shows |
|---|---|
| Empty query | All rows; the first one is selected. |
| Loading | Panel opens at once with the rows already known; no spinner row. |
| No match | Centred "No matches for "{query}"" (query cut to 32 characters with an ellipsis) and "Try a seat, command, skill or action name." No rows, nothing selected, footer "0 results" with no Enter action. Search keeps focus and the query. |
| Unavailable command | Stays listed, muted, with its reason as second text, never hidden. Enter chip reads "Unavailable" and Enter does nothing. |
| Skipped definitions | One muted row, "{n} definition(s) skipped", second text "Check the command and skill definitions." Enter chip "Details". |
| Details open | Enter expands lines inline under the row: file path (cut in the middle, full text in tooltip), then stored reason after a dot. Only stored text, no inferred reasons or raw errors. Chip reads "Hide"; Enter again or Left collapses. Up and Down skip the detail lines. |
| Many skipped | First 5 lines, then plain muted "{k} more" with no action. |
| No project open | "Open folder" is listed first, runnable, Enter chip "Open", same picker as the empty-state button. "New work" and other project-bound commands are listed muted with "Open a project folder first." Searching "folder", "open" or "project" finds Open folder. |
| Long content | Names truncate with a tooltip; footer and chips stay visible. |

## Keys
Up/Down or Ctrl-P/Ctrl-N move and wrap. Enter runs. Esc collapses details first, then closes and returns focus to where it was. Typing always goes to search. Hover selects; click runs.
