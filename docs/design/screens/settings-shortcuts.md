# Settings > Shortcuts

**Job:** "See which key does what, and change one in a few seconds."

**Primary action:** click a shortcut (or focus its row and press Enter), then press the new keys. A valid chord saves immediately. Conflicts wait in the row for Swap or Cancel, and Escape cancels without changing the binding. There is no Save button (ia.md, Settings row).

## Product wording decision

- The sidebar destination is "Settings". When that destination opens the existing shortcuts-only view, its page title is "Settings", with "Shortcuts" as the section title. A direct Shortcuts destination, if implemented separately, is titled "Shortcuts". Do not imply unbuilt Settings sections are available.
- Shortcut groups use the shared action table's existing labels: "General", "Work", "Seat", "Inbox" and "Navigation". Do not duplicate or invent groups.
- Instruction: "Select a shortcut, then press the new keys." Filter: "Filter by action or key". Empty filter: "No shortcuts match “{query}”." and "Clear filter".
- Edit state: "Type shortcut"; hint "Press Escape to cancel. Backspace or Delete clears." Conflict: "Used by {action}" with "Swap" and "Cancel" only when those actions are available. Keep "Reset", "Restore defaults", "Undo" and "Open keymap file" for their existing actions.
- File error: "Your keymap file has an error on line {line}. Hull is using the default shortcuts." Show "Open keymap file" if available. Never claim a change saved on an error.

These are interaction-copy decisions, not verification that new Settings navigation has shipped. The existing `open_settings` currently opens `ShortcutsView`; make its displayed title match the actual entry point when UI1 builds S1.

## Closest references

- Zeron Settings > Shortcuts (MIT, `zeron/crates/ui/src/settings/shortcuts.rs`, adapt freely): grouped rows, click-to-record chip, Escape cancels, per-row Reset, Restore defaults. Hull keeps its existing visual system and adds inline conflict Swap/Cancel. Annotated crop: [shortcuts-ref.webp](../ia/shortcuts-ref.webp).
- Zed keymap editor (GPL, learn only, `zed/crates/keymap_editor`): action-name filter, a Conflicts filter, unbound actions listed, edits written back to a keymap file the user can open.

Hull has about 20 named actions, so use Zeron's grouped list, not Zed's six-column table. Take only Zed's filter field and conflict marking.

## Where it lives

- Settings is a main-area page: the sidebar footer settings entry, `⌘,`, and the palette ("Open settings", "Open shortcuts") all lead to it. Shortcuts is its first section.
- Only list sections that are built. No placeholder nav items for Providers, Away and so on.
- Content column: max width 720, centered, same side padding as project home. Check it at 900 and 1600 wide.

## Layout, top to bottom

1. **Header.** Title "Settings" for the Settings destination, section title "Shortcuts". Muted line: "Select a shortcut, then press the new keys." On the right, the ghost button "Open keymap file" (reveals the file Hull reads). It hides while the file error banner shows, so the action appears once, beside the problem.
2. **Filter field.** Placeholder "Filter by action or key". It matches the action name and the displayed keys (typing "⌘K" or "cmd k" finds Command palette). `⌘F` focuses it. Next to it, a "N conflicts" toggle chip, shown only when N > 0, that filters to conflicting rows.
3. **Groups**, in this order, each with a small section label like project home's: General (Command palette, Toggle sidebar, Settings), Work (New work, Start work, Schedule), Seat (Take control / Hand back), Inbox (Accept, Reject proposal, Retry, Next, Previous, Snooze, Open Inbox), Navigation. The groups and labels come from the shared action table, never hand-listed in the view.
4. **Footer.** The ghost button "Restore defaults", shown only when anything is customized. It applies immediately, with Undo beside the footer action and no confirm dialog.

## Row

- Square, full width, `ROW_HEIGHT`. Full-row hover, selected and focus states from `theme.rs`, same as sidebar rows.
- Left: the action name (body size). Under it, an optional muted scope ("In the Inbox", "In the Inbox when a proposal can be rejected", "In the Inbox when retry is available", "In a seat") when the binding only works there.
- Right: the key chip, using the same kbd component the palette uses (one component, one look). Customized rows show a ghost "Reset" before the chip. A changed row shows "Undo" beside its key chip. Unbound actions show a muted "Add shortcut" chip instead.
- Tooltip on the chip: "Change shortcut for <action>".

## States

| State | What shows |
|---|---|
| Default | Groups with chips. |
| Recording | The chip reads "Type shortcut" and shows the cancel/clear keys in the same row. Bound actions do not fire while a chord is being recorded. Escape cancels and keeps the old binding. Backspace or Delete clears and saves the binding as unbound. Clicking elsewhere or moving focus away cancels. |
| Conflict | The attempted chord stays visible, the row names the action already using it, and offers Swap and Cancel. No file or binding changes until Swap is chosen. Escape and focus loss cancel. Swap moves the current binding to the conflicting action and saves both together. |
| Conflict from file | When a hand-edited keymap file has two actions on one key, both rows show a warning mark and the tooltip "Also bound to <other action>". The conflicts chip counts them. Dispatch follows the documented winner, and the row says which one wins. |
| Customized | "Reset" appears only when a row differs from its default. A row change shows Undo next to that row. Restore defaults appears in the footer when anything is customized and has a global Undo. |
| No filter match | One muted line, "No shortcuts match <text>." plus a "Clear filter" link. |
| File error | A banner above the list: "Your keymap file has an error on line N. Hull is using the default shortcuts." plus "Open keymap file". No silent fallback. |

## Keyboard

- Tab moves to Filter, then the list. Up and Down move between rows (shared list pattern from A4). Home and End go to the first and last row.
- Enter or Space on a row starts recording. Escape cancels. Backspace or Delete while recording clears that binding; on a focused row, they also clear its binding. Tab leaves recording without saving. Clicking elsewhere or moving focus away cancels the in-progress edit.
- `⌘,` opens the page from anywhere. Escape in the empty filter returns focus to the list.

## One table, one display format

- Every place that shows a key reads it from the shared action table: palette, menus, tooltips, button hints and this page. The display format is always macOS glyphs: `⇧⌘T`, `⌘⏎`, `⌘K`.
- Hard-coded checks like `modifiers.platform && key == "k"` in `shell.rs` and the views go through named actions, so a rebind actually changes dispatch. Acceptance: rebind Command palette in this page, press the new key and the palette opens, press the old key and nothing happens.
- Not listed, because they're not rebindable: `⌘Q` (system), plain text-field editing keys, palette-local navigation aliases such as Ctrl-P and Ctrl-N, Tab and Shift-Tab focus movement.

## Evidence for the PR

Window-only captures, light and dark, at 900 and 1600: default, recording with its inline hint, pending conflict with Swap/Cancel, a file conflict, no filter match, and file error. Include an AE-diffed before and after for a rebind made by keyboard only.

## Exact values for S1 and S5 (UI1)

- **S1 title.** Page title "Settings", `PAGE_TITLE_SIZE`, `PAGE_TITLE_LINE`, semibold, `text`. Under it the first section heading "Shortcuts" `TITLE_SIZE` semibold `text`, `mt(spacing::LG)`, with the muted instruction line under it (`BODY_SIZE`, `spacing::XXS`). The header button "Open keymap file" is on the section heading line, right aligned. The window or tab title also reads "Settings". If a direct Shortcuts destination is added later, only then is the page title "Shortcuts".
- **S5 group labels.** General, Work, Seat, Inbox, Navigation: `META_SIZE`, `text_muted`, semibold, not uppercase, `mt(spacing::LG)` above the first group-after-the-first and `mb(spacing::XS)` below. The first group sits `spacing::MD` under the section heading. Rows keep `BODY_SIZE` `text`, so the label is quieter than its rows.
- **Check.** Light and dark, one frame each, at 900 and 1600 wide, group labels visibly lighter than row text.
