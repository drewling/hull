# Settings > Shortcuts
Job: "See which key does what, and change one in a few seconds." A grouped, filterable list of about 20 named actions with in-place editing, plus Providers sign-in and status.
Primary action: click a shortcut (or focus the row and press Enter), then press the new keys; a valid chord saves at once, no Save button.

## Layout
```text
Settings sidebar (replaces the app sidebar at 960px and wider): Back to Hull, "Settings", then Providers, Learned, Shortcuts, Input, Skills as 28px rows whose hover and selected fill is an inset (8px) rounded (6px) highlight, like the app sidebar
Shortcuts page: Shortcuts [Open keymap file] / Select a shortcut, then press the new keys. / [ Filter by action or key ]
  General / Work / Inbox / Navigation (muted labels); rows "Action name (+ muted scope)  [Reset] [key chip]"; [Restore defaults] only when customized
```
Reached from the sidebar footer, Cmd-comma, and the palette ("Open settings", "Open shortcuts"). The sidebar shows one page at a time (Up/Down moves between entries, Back to Hull returns to where Settings was opened); below 960px or with the sidebar collapsed the app sidebar or rail stays and the same entries show as a row above the page. Column max 720 centred. Groups and order come from the shared action table, and so do all key displays (macOS glyphs).

## States
| State | What shows |
|---|---|
| Default | Groups with chips; unbound actions show a muted "Add shortcut" chip. Chip tooltip "Change shortcut for {action}". |
| Recording | Chip reads "Type shortcut" with "Press Escape to cancel. Backspace or Delete clears." in the recording row only (the row grows and the rows below reflow; rows at rest reserve no hint line); focus ring, no inverted fill; bound actions do not fire. Escape or leaving the row cancels; Backspace/Delete saves unbound. |
| Conflict | Chord refused; row says "Already used by {action}"; old binding stays. Shown in that row only. A rebound key's old binding no longer fires. |
| Conflict from file | Both rows show "Conflict"; tooltip and detail name the other action and the winner, which dispatch follows. |
| Customized | Ghost "Reset" before the chip; "Restore defaults" in footer, applies at once, no confirm. |
| No filter match | Muted "No shortcuts match "{query}"." with a "Clear filter" link. |
| File error | Shared error toast: "Keymap error on line {line}; using defaults." The header keeps "Open keymap file" available. Never claim an edit saved. |
| Long content | Names and scope lines truncate with a tooltip; chip stays visible. |
| Providers row | A saved session is checked at once with the model list request, after sign-in, at launch and on Retry, never in a loop. Shows "Checking…" while it runs, "Connected" once the provider accepts it, "Access was refused. Sign in again." when it refuses, "Couldn't check access. Retry." when it cannot be reached, "Not connected." or "Checking saved credentials…". Each row names its provider in text; there is no logo tile because the marks have no verified permission to ship. |
| Providers partial | "Connected, but Hull could not refresh provider models. Refresh models." with a Refresh models button (route refresh only; selected route and default model unchanged). Reconnect reuses the existing profile and never adds a duplicate. |
| Providers failure | One fixed sentence per cause with Try again, e.g. "Hull couldn't open the system browser. Try again." or "Provider connection couldn't be completed. Check your provider account and try again."; never the raw error. Cancel changes nothing and shows no error. |
| Appearance, app icon | Under the appearance menu, "App icon" and one row of choices: Classic, Glass, Midnight, Matt black, Iridescent, Ember, each the icon at 48pt with its name below. The chosen one has an accent border on the selected fill. The row is one Tab stop; arrows move the choice and wrap, and a choice applies to the Dock at once with no confirmation. A failed save or missing artwork shows one error toast. The row wraps in a narrow window. |
| Voice model, not installed | Card "Parakeet v3": "Not installed", "487 MB download · NVIDIA · CC BY 4.0", button "Download voice model". Starts only on that click. The composer microphone shows the same need and opens this page. |
| Voice model, installing | "Downloading" with "N of 487 MB" and a bar, then "Preparing voice model" with "Verifying and installing…" and the Hull spinner (no percentage). Button "Cancel"; Escape never cancels. |
| Voice model, stopped | "Cancelling…" with "Stopping safely…" and no button until the installer has returned; then back to Not installed with no error. Keyboard focus returns to the button only after a keyboard cancel. |
| Voice model, download or install failed | "Couldn’t install voice model." with a "Retry" button. Retry starts over; it does not resume. Raw errors are not shown or logged. |
| Voice model, previous folder kept | If Hull could not restore the previous folder, show "Model folder kept" and "Hull could not restore the previous folder. It remains at {retained path}. Check it before trying again." Show the actual retained path as safe display text. No Retry button. |
| Voice model, ready or incomplete | "Model files present" and "NVIDIA · CC BY 4.0" mean the required files exist and are nonempty, not that the recognizer has validated them. An empty or incomplete model folder shows "Model incomplete", "The voice model folder is empty or incomplete. Downloading again replaces it." and the button "Download again". Replacement starts only on that click, only for an incomplete model that carries Hull's own NOTICE.txt (or an empty folder) and only after the new one is downloaded and verified; a link, a plain file, or model-named files with no Hull NOTICE.txt are left untouched and the card says "Model folder left untouched", "Hull could not confirm it can safely replace this folder. Move it away, then reopen this page." from first render (it does not claim who wrote the files). Nothing is removed on page open. |

## Keys
Tab: Filter then list. Up/Down, Home/End move rows. Enter or Space records; Escape cancels; Backspace/Delete clears. Cmd-F filters, Cmd-comma opens Settings. Not rebindable: Cmd-Q, text editing, Ctrl-P/N, Tab. Providers is the only place that signs in; seat and lead-chat routes return with draft and model unchanged, and never swap a route silently.
Reference: [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp), [Writer agents](../references/mobbin/17-writer-agent-list.webp)
