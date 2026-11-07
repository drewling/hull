# Command palette

User job: "Do anything from the keyboard" (ia.md, Palette and menus). Opens with Cmd-K, runs with Enter, closes with Esc. Shortcuts and the shared action table are in [settings-shortcuts.md](settings-shortcuts.md).

## Layout, top to bottom

A centred panel over a scrim, `surface` fill, 1 px `border`, `SURFACE_RADIUS`.

1. **Search row.** `PALETTE_SEARCH_HEIGHT` (44). Search icon, then the query at `BODY_SIZE`. Empty placeholder: "Search seats and actions", `text_faint`. A small Esc key chip sits at the right.
2. **Results.** Rows at `LIST_ROW_HEIGHT` (32), full-width hover and selected fill from `theme.rs`, scrolling inside the panel. The first result is selected on open and after each keystroke.
3. **Footer.** `META_SIZE`, `text_muted`. Left: "1 result" or "{n} results". Right: the Enter action for the selected row ("Run", "Open", "Use", "Retry"), as a key chip with its label.

## Rows

Seats, commands and prompt commands share one row: icon, name, then the key chip right aligned when the command has a shortcut. A command that cannot run now stays in the list, muted, and its reason shows as the row's second text, never hidden. The selected row's Enter label reads "Unavailable" for these.

## No match

When the query matches nothing:

- One centred block in the results area, min height 120: "No matches for "{query}"" at `BODY_SIZE` (the query is truncated to 32 characters with an ellipsis), and under it "Try a seat, command, skill or action name." at `META_SIZE`, `text_muted`.
- No result rows at all. There is no "Clear search" row and nothing is selected. Backspace or Esc is the way back, and the footer reads "0 results" with no Enter action.
- The search field keeps focus and the query so the user can edit it.

## Keyboard

Up and Down, or Ctrl-P and Ctrl-N, move the selection and wrap at the ends. Enter runs the selected row. Esc closes and returns focus to where it was. Typing always goes to the search field. Hover moves the selection, and a click runs the row.

## Capture checks

Light and dark at 900 and 1280 wide: open with the empty query, many results with a scrolled list, one result, no match, and an unavailable command with its reason.
