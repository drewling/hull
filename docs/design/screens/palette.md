# Command palette

User job: "Do anything from the keyboard" (ia.md, Palette and menus). Opens with Cmd-K, runs with Enter, closes with Esc. Shortcuts and the shared action table are in [settings-shortcuts.md](settings-shortcuts.md).

## Layout, top to bottom

A centred panel over a scrim, `surface` fill, 1 px `border`, `SURFACE_RADIUS`.

1. **Search row.** `PALETTE_SEARCH_HEIGHT` (44). Search icon, then the query at `BODY_SIZE`. Empty placeholder: "Search seats and actions", `text_faint`. A small Esc key chip sits at the right.
2. **Results.** Rows at `LIST_ROW_HEIGHT` (32), full-width hover and selected fill from `theme.rs`, scrolling inside the panel. The first result is selected on open and after each keystroke.
3. **Footer.** `META_SIZE`, `text_muted`. Left: "1 result" or "{n} results". Right: the Enter action for the selected row ("Run", "Open", "Use", "Retry"), as a key chip with its label.

## Rows

Seats, commands and prompt commands share one row: icon, name, then the key chip right aligned when the command has a shortcut. A command that cannot run now stays in the list, muted, and its reason shows as the row's second text, never hidden. The selected row's Enter label reads "Unavailable" for these.

## Skipped definitions row

When command or skill definitions were skipped (malformed, duplicate or shadowed), the palette shows one aggregate row, "{n} definition(s) skipped", in the muted unavailable style with the second text "Check the command and skill definitions." Ordinary unavailable commands do not change: Enter stays "Unavailable" and does nothing.

- **Footer.** When this row is selected the Enter chip reads "Details".
- **Enter** expands the details inline under the row, inside the results list. It does not close the palette, open a dialog or leave the palette. Enter again, or Left, collapses them. Esc collapses first when open, and closes the palette only when already collapsed. The chip then reads "Hide".
- **Detail lines.** One per skipped definition, in stored order, `META_SIZE`, `text_muted`: the file path, then the stored reason after a `·`. The path truncates in the middle so the file name stays visible, with the full text in a tooltip. Show only what is stored. Never infer a reason, and show no raw ids or error dumps.
- **Rows below** move down. The selection stays on the aggregate row and Up and Down continue through the normal results, skipping the detail lines (they are text, not targets).
- **Many.** Show 5 lines and then "{k} more" as plain muted text, no action. Full lists live in the definition files.
- **Capture.** Light and dark: the collapsed row selected with "Details", and the expanded state with a long path.

## Fresh store (no project open)

With no project open, the palette still has something to do.

- **Open folder** is always listed, with the same label and action as the empty-state button, and runs the same folder picker. It is a normal runnable row (icon, name, shortcut chip if one exists), never muted. Enter chip: "Open".
- **New work** stays in the list, muted, with the second text "Open a project folder first." The selected row's Enter chip reads "Unavailable", per Rows. Once a project is open it becomes runnable and the reason disappears.
- Other project-bound commands follow the same rule: listed, muted, same reason. No new wording per command.
- Order: Open folder before any muted row, so the first result on an empty query is something that runs. Searching "folder", "open" or "project" finds it.
- Capture: light and dark, fresh store with the empty query, and with "new" typed (New work muted with its reason).

## No match

When the query matches nothing:

- One centred block in the results area, min height 120: "No matches for "{query}"" at `BODY_SIZE` (the query is truncated to 32 characters with an ellipsis), and under it "Try a seat, command, skill or action name." at `META_SIZE`, `text_muted`.
- No result rows at all. There is no "Clear search" row and nothing is selected. Backspace or Esc is the way back, and the footer reads "0 results" with no Enter action.
- The search field keeps focus and the query so the user can edit it.

## Keyboard

Up and Down, or Ctrl-P and Ctrl-N, move the selection and wrap at the ends. Enter runs the selected row. Esc closes and returns focus to where it was. Typing always goes to the search field. Hover moves the selection, and a click runs the row.

## Capture checks

Light and dark at 900 and 1280 wide: open with the empty query, many results with a scrolled list, one result, no match, and an unavailable command with its reason.
