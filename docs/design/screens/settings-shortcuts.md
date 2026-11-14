# Settings > Shortcuts
Job: "See which key does what, and change one in a few seconds." A grouped, filterable list of about 20 named actions with in-place editing, plus Providers sign-in and status. Primary action: click a shortcut (or focus the row and press Enter), then press the new keys; a valid chord saves at once, no Save button.

## Layout
```text
Settings  (page; sections: Providers, What Hull has learned, Shortcuts, Voice, File access)
Shortcuts [Open keymap file] (select a shortcut, then press the new keys)
[ Filter by action or key ] -> General / Work / Seat / Inbox / Navigation (muted labels)
  Action name (+ muted scope line)   [Reset] [key chip]
  ...
[Restore defaults]  (only when customized) | File access [Limit file tools to project folders: off]
```
Reached from the sidebar footer, Cmd-comma, and the palette ("Open settings", "Open shortcuts"). Column max 720 centred. Groups and order come from the shared action table, and so do all key displays (macOS glyphs). File access defaults off; when on, file tool paths must resolve inside the selected project's canonical root, Hull chat must name a project, and scans skip symlink entries with an incomplete disclosure. Shell, MCP, hooks, `@file`, commands and skills are unaffected. The switch is disabled until Runtime is ready; save failure preserves the previous value.

## States
| State | What shows |
|---|---|
| Default | Groups with chips; unbound actions show a muted "Add shortcut" chip. Chip tooltip "Change shortcut for {action}". |
| Recording | Chip reads "Type shortcut" with "Press Escape to cancel. Backspace or Delete clears." in a reserved hint line; focus ring, no inverted fill; bound actions do not fire. Escape or leaving the row cancels; Backspace/Delete saves unbound. |
| Conflict | Chord refused; row says "Already used by {action}"; old binding stays. Shown in that row only. A rebound key's old binding no longer fires. |
| Conflict from file | Both rows show "Conflict"; tooltip and detail name the other action and the winner, which dispatch follows. |
| Customized | Ghost "Reset" before the chip; "Restore defaults" in footer, applies at once, no confirm. |
| No filter match | Muted "No shortcuts match "{query}"." with a "Clear filter" link. |
| File error | Banner: "Your keymap file has an error on line {line}. Hull is using the default shortcuts." plus "Open keymap file" (hidden from the heading meanwhile). Never claim an edit saved. |
| Long content | Names and scope lines truncate with a tooltip; chip stays visible. |
| Providers row | Shows "Signed in. Access is checked when a request runs.", "No saved sign-in" or "Checking saved credentials…", plus "Routes up to date" or "Couldn't refresh routes". Never says access is verified. |
| Providers partial | "Signed in, but Hull couldn't refresh its model routes." with ghost Retry (route refresh only; selected route and default model unchanged). Reconnect reuses the existing profile and never adds a duplicate. |
| Providers failure | Cause when known (e.g. "Sign-in was not completed") with Try again; else "Sign in failed. Try again." Cancel changes nothing and shows no error. |

## Keys
Tab: Filter then list. Up/Down, Home/End move rows. Enter or Space records; Escape cancels; Backspace/Delete clears. Cmd-F filters, Cmd-comma opens Settings. Not rebindable: Cmd-Q, text editing, Ctrl-P/N, Tab. Providers is the only place that signs in; seat and lead-chat routes return with draft and model unchanged, and never swap a route silently. References: [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp), [Writer agents](../references/mobbin/17-writer-agent-list.webp)
