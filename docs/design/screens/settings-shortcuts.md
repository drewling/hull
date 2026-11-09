# Settings > Shortcuts

**Job:** "See which key does what, and change one in a few seconds."

**Primary action:** click a shortcut (or focus its row and press Enter), then press the new keys. A valid chord saves immediately. If another action already uses it, Hull refuses the chord and names that action. Escape cancels recording without changing the binding. There is no Save button (ia.md, Settings row).

## Closest references

- Zeron Settings > Shortcuts (MIT, `zeron/crates/ui/src/settings/shortcuts.rs`, adapt freely): grouped rows, click-to-record chip, Escape cancels, per-row Reset and Restore defaults. Hull keeps its existing visual system and refuses a chord already used by another action, naming that action. Visual bar: the grouped rows in [replit-settings-05](../references/replit-settings-05.jpg) and [gumloop-settings](../references/gumloop-settings.jpg). The Zeron and Zed lines here are code sources only.
- Zed keymap editor (GPL, learn only, `zed/crates/keymap_editor`): action-name filter, a Conflicts filter, unbound actions listed, edits written back to a keymap file the user can open.
- [Attio Web Screen on Mobbin](https://mobbin.com/screens/32cea3b9-598c-46f0-af99-8beebfa3e23a): grouped settings navigation, a breadcrumb and a focused detail page with permission scopes. Use it only as a hierarchy reference for nested settings. Do not copy its CRM taxonomy or permission-picker complexity: Hull's Shortcuts section remains a searchable, grouped action list with immediate in-place edits.

Hull has about 20 named actions, so use Zeron's grouped list, not Zed's six-column table. Take only Zed's filter field and conflict marking.

## Where it lives

- Settings is a main-area page: the sidebar footer settings entry, `⌘,`, and the palette ("Open settings", "Open shortcuts") all lead to it. Shortcuts is its first section.
- Only list sections that are built: Providers, Shortcuts, Voice.
- Content column: max width 720, centered, same side padding as project home.

## Layout, top to bottom

1. **Header.** The Settings destination and window or tab title read "Settings" (`PAGE_TITLE_SIZE`, `PAGE_TITLE_LINE`, semibold, `text`); "Shortcuts" is its first section (`TITLE_SIZE`, semibold, `text`, `spacing::LG` above). A direct Shortcuts destination, if added later, is titled "Shortcuts". Put the muted instruction "Select a shortcut, then press the new keys." below the section title (`BODY_SIZE`, `spacing::XXS`). Right-align the ghost button "Open keymap file" on the section heading line; it reveals the file Hull reads. It hides while the file error banner shows, so the action appears once, beside the problem.
2. **Filter field.** Placeholder "Filter by action or key". It matches the action name and the displayed keys (typing "⌘K" or "cmd k" finds Command palette). `⌘F` focuses it. No matches show "No shortcuts match “{query}”." and a "Clear filter" link.
3. **Groups.** Use the shared action table's labels and order: General, Work, Seat, Inbox and Navigation. Do not hand-list groups in the view. Labels use `META_SIZE`, `text_muted`, semibold and no uppercase, with `spacing::LG` above groups after the first and `spacing::XS` below. The first group sits `spacing::MD` below the section heading; labels remain quieter than the `BODY_SIZE` `text` rows.
4. **Footer.** The ghost button "Restore defaults", shown only when anything is customized. It applies immediately with no confirm dialog.

## Row

- Square, full width, `ROW_HEIGHT`. Full-row hover, selected and focus states from `theme.rs`, same as sidebar rows.
- Left: the action name (body size). Under it, an optional muted scope ("In the Inbox", "In the Inbox when a proposal can be rejected", "In the Inbox when retry is available", "In a seat") when the binding only works there. The words match the action names exactly, so the product name is written "New work" (never "New Work") in every scope line: "New work is open" under Start work and Schedule work, and "Anywhere except while New work is open" under Switch project. Anywhere else a scope names a screen or object, use that screen's own sentence-case name ("In the Inbox", "In a seat", "Project Home").
- Right: the key chip, using the same kbd component the palette uses (one component, one look). Customized rows show a ghost "Reset" before the chip. Unbound actions show a muted "Add shortcut" chip instead.
- Tooltip on the chip: "Change shortcut for <action>".

## States

| State | What shows |
|---|---|
| Default | Groups with chips. |
| Recording | The chip reads "Type shortcut" and shows the hint "Press Escape to cancel. Backspace or Delete clears." in the same row. The chip uses the focus ring on the normal chip fill, never a solid inverted fill, so it is not heavier than a primary button. The row reserves the hint line at rest so recording does not move the page. Bound actions do not fire while a chord is being recorded. Escape cancels and keeps the old binding. Backspace or Delete clears and saves the binding as unbound. Clicking elsewhere or moving focus away cancels. |
| Conflict | The attempted chord is refused immediately. The row's notice says "Already used by {action}" and the existing binding remains unchanged. The notice appears in the row only, never a second time elsewhere on the page. |
| Conflict from file | Both affected rows show a "Conflict" label. The tooltip names the other action, and inline detail names the conflicting action and the winner. Dispatch follows that winner. |
| Customized | "Reset" appears only when a row differs from its default. Restore defaults appears in the footer when anything is customized. |
| No filter match | One muted line, "No shortcuts match “{query}”." plus a "Clear filter" link. |
| File error | A banner above the list: "Your keymap file has an error on line {line}. Hull is using the default shortcuts." plus "Open keymap file" when available. No silent fallback and never claim an edit was saved. |

## Keyboard

- Tab moves to Filter, then the list. Up and Down move between rows (shared list pattern from A4). Home and End go to the first and last row.
- Enter or Space on a row starts recording. Escape cancels. Backspace or Delete while recording clears that binding; on a focused row, they also clear its binding. Tab leaves recording without saving. Clicking elsewhere or moving focus away cancels the in-progress edit.
- `⌘,` opens the page from anywhere. Escape in the empty filter returns focus to the list.

## One table, one display format

- Every place that shows a key reads it from the shared action table: palette, menus, tooltips, button hints and this page. The display format is always macOS glyphs: `⇧⌘T`, `⌘⏎`, `⌘K`.
- Rebinding updates dispatch: after changing Command palette here, its new key opens the palette and its old key no longer does.
- Not listed, because they're not rebindable: `⌘Q` (system), plain text-field editing keys, palette-local navigation aliases such as Ctrl-P and Ctrl-N, Tab and Shift-Tab focus movement.

## Providers: sign-in, status and retry

Settings > Providers is the only place that signs in, reconnects, signs out or retries a provider profile. The seat composer and New work model picker only route here and never run sign-in themselves.

- **Coming from a seat or New work.** The entry opens Providers and, after sign-in or Back, returns to the same seat or dialog with the unsent draft and the chosen model and route unchanged. Coming here never resets the draft or the selection.
- **Cancel.** Cancelling sign-in changes nothing: saved config and credentials stay as they were and the row returns to its prior status. Cancel is not an error and shows no failure line.
- **Existing profile.** Reconnect reuses the profile. It never adds a duplicate.
- **Honest status.** Each profile row shows what is saved now, in two parts: sign-in ("Signed in", "No saved sign-in", "Checking saved credentials…") and routes ("Routes up to date", "Couldn't refresh routes"). Never say provider access is verified. A signed-in row reads "Signed in. Access is checked when a request runs."
- **Partial success.** Sign-in saved but route refresh failed: show "Signed in, but Hull couldn't refresh its model routes." with a **Retry** ghost action on that row that re-runs only the route refresh. Sign out stays available but is not the only action. Do not change the selected route or default model on failure or on retry.
- **Sign-in failure.** A real failure says what failed when known (for example "Sign-in was not completed") with **Try again**. Use the generic "Sign in failed. Try again." only when the cause is unknown.
- **Sending.** A seat or New work can send only when the selected route is usable. Until then the composer keeps its existing unavailable state and sign-in action. A route is never swapped silently to make sending possible.
