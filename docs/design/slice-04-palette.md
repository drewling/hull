# Slice 04 command palette visual brief (U3)

Owner: design.designer. Date: 2026-10-21. Status: visual authority for U3, extending section 7 of the [workbench brief](slice-04-workbench.md). The tokens, type, spacing and checklist rows C1 to C14 there still apply. Where this file and workbench section 7 differ, this file wins.

Scope: the Cmd-K palette on the fixture backend, per [PLAN.md](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md) row U3: a typed action registry, search across actions and seats, shortcut hints, arrows, Enter and Escape with focus return, explicit unavailable reasons and stable-ID execution. No Runtime wiring. Pinned GPUI 0.2.2, app-local GPUI actions, the existing fixture roster.

## 1. Design read

The palette is the fastest way to answer "which seats need me" and act on it without the mouse. It must feel instant, never run the wrong thing, and say plainly why an action can't run. It is a quiet list, not a menu of features: one field, a few short sections, one highlighted row, a footer that teaches the keys.

## 2. Open and close

| Trigger | Result |
| --- | --- |
| Cmd-K anywhere in the window | Opens with an empty query, first row selected. Cmd-K while open closes it. |
| Click the project switcher | Opens scoped to projects (section 6.4). |
| Escape | Closes, unless an IME composition is active (then it cancels the composition only). |
| Click outside the palette | Closes. The click does not also act on what was under it. |
| Running an available row | Closes, then runs. |
| Enter on an unavailable row | Stays open and runs nothing (section 5). |

- **Focus return.** On close without running anything, focus goes back to exactly the element that had it, with its focus ring if the keyboard was in use (the `keyboard_navigation_active` rule from U2b). When a row moves focus on purpose (going to a seat focuses the seat detail), focus goes to that target instead.
- **Terminal keys are not stolen.** Cmd chords belong to the app and never reach the PTY, so Cmd-K always opens the palette, even with the terminal focused under human control. Plain keys, Ctrl chords, arrows, Escape and Return reach the PTY only while the palette is closed. While it is open, no key reaches the PTY. The Escape or Return that closes the palette is consumed and never replayed into the terminal.
- **No scrim.** The workbench stays visible and unchanged behind the palette. Separation comes from `raised`, the floating shadow and, in light mode, the 1 px `border` (workbench 3.3).

## 3. Layout

```text
   12                                                   12
  +------------------------------------------------------+   radius 10, raised
  | (search)  Search seats and actions            [esc]  |   44
  |------------------------------------------------------|   1 px border
  |  Actions                                             |   24 header
  | |[icon] Take control  Seat · impl            [⌘⇧T] | |   32 row, selected
  |  [icon] Pause automatic delivery  Run · impl         |   32
  |  Recent seats                                        |   24
  |  ●  impl  core · Running                        12s  |   32
  |------------------------------------------------------|   1 px border
  |  [↑↓] Navigate  [↵] Run  [esc] Close       9 results |   32 footer
  +------------------------------------------------------+
```

- **Size.** Width `min(560, window width - 32)`. Height follows content, with no animation. Max height `min(420, window height - top - 16)`. Top at 18% of window height. At 760 x 480 that is top 86 px and max height 378 px.
- **Horizontal rhythm.** Every content edge starts 12 px from the palette edge: the magnifier, section headers, row icons and footer hints. Rows are inset 4 px on each side (row width = palette width - 8) with 8 px inner padding, which puts the row icon at 12 px.
- **Search field.** 44 px. Magnifier 16 px in `text_faint`, 8 px gap, query in `type_body` `text`, placeholder "Search seats and actions" in `text_faint`. Right: an `esc` keycap (workbench 7.1). This replaces the `⌘K` keycap in workbench section 7: once the palette is open, the useful hint is how to leave. No outline and no focus ring on the field. It always holds focus while the palette is open, and the caret shows it.
- **List.** 4 px padding top and bottom. Section header 24 px, `type_label` `text_muted`, sentence case. 4 px gap between the last row of a section and the next header. Rows 32 px.
- **Footer.** 32 px, 1 px `border` on top, `type_meta`. Left: keycap hints "↑↓ Navigate", "↵ Run", "esc Close", 12 px apart. The Return verb follows the selected row: "Run" for an action, "Open" for a seat or project, "Clear" for Clear search. Right: the result count ({n} results, "1 result") in `text_faint`. It counts matches, not rendered rows: unavailable actions count, headers and Info rows don't, and seats beyond the 50 cap still count ("80 results" with 50 seat rows shown).

## 4. Rows

All rows are one line, 32 px, radius 6.

```text
[16 icon][8][label][8][context, truncates first][8][right slot]
```

| Row kind | Icon slot | Label | Context (`type_meta`, `text_muted`) | Right slot |
| --- | --- | --- | --- | --- |
| Action | 16 px line icon from workbench 3.4 (per-action names listed there), `text_muted` | `type_body`, `text` | "{Group} · {target}", for example "Run · impl" | Shortcut keycaps, or nothing |
| Unavailable action | same icon, `text_faint` | `type_body`, `text_faint` | same | The reason, `type_meta`, `text_faint` (replaces the keycaps) |
| Seat | Status glyph, 8 px ink in the 16 px slot, status color (workbench 5.2) | Seat name, `type_body`, `text` | "{pod} · {status label}", for example "core · Waiting". Ungrouped seats show the status label only | Age, `type_meta`, `text_faint`, tabular, right-aligned |
| Project | 16 px folder icon, `text_muted` | Project name | none | "Current" in `text_faint` for the open project |
| Info (not selectable) | none | `type_meta`, `text_muted` | none | none |

- **Truncation.** The context truncates first, then the label at the end. The right slot never clips. Seat names follow workbench 4 (middle truncation for names ending in an index or ID). The full text is in the accessibility label.
- **Match highlight.** Matched characters in the label are `accent` at weight 600. Context and right slot are never highlighted. A row that matched only by keyword (section 7.2) shows no highlight.
- **Seat rows keep the status label.** The glyph and its color are never the only status signal (C10), so the context always names the status.
- **Ellipsis convention.** An action whose label ends in "…" opens a follow-up (a sheet, a confirm or a scoped list) instead of acting at once.
- **Running a seat row** selects that seat in the roster and moves focus to its detail view. It never changes control.
- **Shortcut hints never lie.** Keycaps are rendered from the same binding table that registers the keys. An action without a binding shows no keycap. No placeholder hints.

## 5. Selection, focus ring and unavailable rows

- **One highlighted row.** The selected row has a `selected` fill and a 2 px `accent` bar on its left inner edge, 16 px tall, vertically centered, radius 1. The fill alone is only 1.19:1 (dark) and 1.29:1 (light) against `raised`, which is below the 3:1 non-text rule (C2). The bar is 5.08:1 dark and 4.95:1 light on `selected`, and it is what makes the selection visible.
- **Hover is selection.** Pointer motion moves the selection, so hover and keyboard never light two rows at once. Only real pointer motion counts. Rows scrolling under a resting pointer do not move the selection. This is Zeron's rule (section 10). There is no separate hover style inside the palette.
- **The palette shows no other focus ring.** Focus stays in the search field the whole time, and the selected row is the active descendant. Close brings back the normal 2 px ring on the element that regains focus.
- **Unavailable actions.**
  - With an empty query, the palette suggests only actions that can run now.
  - With a query, every matching action is listed, including ones that can't run, so the user learns why. Unavailable rows sort after runnable rows of the same section.
  - An unavailable row stays selectable. With it selected, the footer's "↵ Run" hint becomes "Unavailable: {reason}" in `text_muted`. Enter runs nothing and keeps the palette open.
  - The reason is a short plain sentence that names the blocker, for example "Seat is offline", "You don't have control", "No held messages". When a recovery exists, it is its own searchable action (for example "Take control"), not a link inside the reason.

## 6. Contents and states

### 6.1 Empty query (default)

1. **Actions**: up to 5 runnable actions, picked in this priority order and skipping any that can't run:
   1. Review held messages (selected seat has held messages)
   2. Hand back control (you have control)
   3. Take control (a seat is selected and you are observing)
   4. Go to next seat that needs you (any Waiting or Failed seat exists)
   5. Toggle sidebar
   6. Switch project…
2. **Recent seats**: up to 5 seats in order of most recently selected. Omitted if none have been selected yet.

### 6.2 Typed query

Sections in fixed order, empty sections dropped: **Seats**, **Actions**, **Projects**. The first row of the first section is selected after every keystroke.

- Seats are capped at 50. If more match, the last line of the section is an Info row "{n} more seats. Keep typing to narrow." This keeps the list a plain scroll view, with no virtualization needed at 1,000 seats.
- Actions and projects are not capped.

### 6.3 No results

```text
| (search)  zzq                                  [esc] |
|------------------------------------------------------|
|                                                      |
|            No matches for "zzq"                      |
|   Try a seat name, a pod, a status or an action.     |
|  |[icon] Clear search                              | |
|------------------------------------------------------|
|  [↑↓] Navigate  [↵] Run  [esc] Close       0 results |
```

- Line 1: `No matches for "{query}"` in `type_body` `text`, centered. The query is truncated at 32 characters with an ellipsis.
- Line 2: "Try a seat name, a pod, a status or an action." in `type_meta` `text_muted`, centered.
- One selectable row, "Clear search", selected, so Enter empties the query and returns to 6.1.
- The list area keeps a 120 px minimum height so the palette doesn't collapse to a sliver. The footer stays.

### 6.4 Project scope

Opened from the project switcher, or by running "Switch project…".

- A scope chip "Projects" sits left of the query: `type_meta` `text_muted` on `hover`, radius 4, padding 2/8, 8 px before the caret.
- The placeholder becomes "Switch to a project". Only Project rows are listed, recent first, the current project marked.
- Backspace on an empty query removes the chip and returns to the full palette (the cmdk "pages" pattern, section 10). Escape closes as usual.

### 6.5 Other states

| State | Palette behavior |
| --- | --- |
| No project open | Actions: "Open project…" ⌘O. Projects: recent projects. No Seats section. |
| Project with no seats | No Seats section and no message. Seat and Run actions are unavailable with "No seats in this project". |
| No seat selected | Seat and Run actions are unavailable with "No seat selected". |
| Runtime disconnected | Seats stay searchable and "go to seat" still works (read-only). Seat and Run actions are unavailable with "Runtime disconnected". |
| Seat Stale | Its Seat and Run actions are unavailable with "Seat is offline". |
| Loading | Not reachable on fixtures. Later: after 150 ms, the first section header reads "Searching…". |

## 7. Action registry, ranking and execution

### 7.1 Registry

Each action is a typed entry with a stable ID, label, group, keywords, optional binding and an availability check that returns either runnable or a reason. Groups for U3:

| ID | Label | Group | Binding | Unavailable when (reason) |
| --- | --- | --- | --- | --- |
| `seat.take_control` | Take control | Seat | ⌘⇧T | "No seat selected"; "You already have control"; "Seat is offline" |
| `seat.hand_back` | Hand back control | Seat | ⌘⇧T | "You don't have control" |
| `seat.show_transcript` | Show transcript | Seat | none | "No seat selected" |
| `seat.show_terminal` | Show terminal | Seat | none | "No seat selected" |
| `run.pause_delivery` | Pause automatic delivery | Run | none | "Delivery is already paused"; "Seat is offline" |
| `run.resume_delivery` | Resume automatic delivery | Run | none | "Delivery is not paused" |
| `run.review_held` | Review held messages… | Run | none | "No held messages" |
| `run.stop` | Stop work… | Run | none | "Seat is not running" |
| `nav.next_needs_you` | Go to next seat that needs you | Go to | none | "No seat needs you" |
| `view.toggle_sidebar` | Toggle sidebar | View | ⌘\ | never |
| `project.switch` | Switch project… | Project | none | never |
| `project.open` | Open project… | Project | ⌘O | never |

- Context for Seat and Run actions is the selected seat's name ("Run · impl"). Go to, View and Project rows show the group only.
- "Stop work…" always opens the confirm. It never stops anything straight from the palette.
- ⌘⇧T maps to whichever of Take control and Hand back is runnable. At most one of the two is runnable at a time, so only that row shows the keycap. The other shows its reason.
- ui.impl may add an action in the PR if the label, group, reason wording and binding follow these rules. New bindings need a line in the PR description so I can check them against macOS and terminal conventions.

### 7.1a Settings commands (U3-10)

Scope and the single settings registry are in [U3-10-SETTINGS.md](../../missions/hull-v1/slices/04-ui-and-seat-view/U3-10-SETTINGS.md). This section owns the names, aliases, grouping and state copy. Agreed with design.architect on #226 at 5b5743d (2026-10-22).

- **Group** `Settings`, sorted after View and before Project. IDs are `settings.<setting>.<value>` for an enum choice and `settings.<setting>.toggle` for a boolean. Every later preference uses this group and pattern. No settings row gets a shortcut.
- **Appearance** is three explicit set commands, never a toggle:

| ID | Label | Context | Aliases |
| --- | --- | --- | --- |
| `settings.appearance.system` | Match system appearance | "Settings", plus "now Dark" or "now Light" when current | theme, mode, auto, system, color scheme, appearance |
| `settings.appearance.light` | Use light appearance | "Settings" | theme, mode, light, day, appearance |
| `settings.appearance.dark` | Use dark appearance | "Settings" | theme, mode, dark, night, appearance |

- The current choice shows "Current" in the trailing slot in `text_faint` (free, since settings rows have no keycaps). It stays runnable. Running it again changes nothing and closes the palette.
- **Increase contrast** is one boolean app request (`settings.increase_contrast.toggle`, aliases contrast, high contrast, accessibility, a11y, legibility). Effective contrast is macOS OR the Hull request:

| Hull request | macOS | Label | Context |
| --- | --- | --- | --- |
| off | off | Increase contrast in Hull | Settings · Off |
| on | off | Stop increasing contrast in Hull | Settings · On |
| off | on | Increase contrast in Hull | Settings · On in macOS |
| on | on | Stop increasing contrast in Hull | Settings · macOS keeps it on |

- The contrast row is always runnable. In the last state it records the request off and the view does not change, which the context already explains. No reason row and no disabled state.
- **Reduce motion**, when motion consumers honor it: `settings.reduce_motion.toggle`, "Reduce motion in Hull" and "Stop reducing motion in Hull", same four contexts. Not registered before then.
- **Feedback**, inline and never a modal. A failed write: "Couldn't save. Dark applies until Hull quits." (with the real value). Never say "Saved". An unreadable file at launch: "Settings file couldn't be read. Using defaults." Success shows nothing extra.
- **Search.** "theme", "dark", "light" and "contrast" rank these rows above seats. The empty query does not list Settings rows. They appear once you type.
- **Not settings:** fixture env vars, sidebar visibility, selected seat and tab, delivery, takeover, away mode and providers.

### 7.2 Matching and ranking

- Case-insensitive. The query is split on whitespace, and every word must match, either in the label or in the keywords. Seats match on name, pod and status label, so "waiting" lists every waiting seat.
- Rank within a section, best first:
  1. label equals the query
  2. label starts with the query
  3. every word matches the start of a word in the label ("tak con" finds "Take control")
  4. every word is contained in the label
  5. a match only in keywords, pod or status
- Ties: most recently used first, then registry order (actions) or roster order (seats). The same query on the same data always gives the same order.
- No subsequence fuzzy matching in U3. REVISIT once real usage shows misses.

### 7.3 Stable-ID execution

- Every row has a stable key: the action ID plus the target seat ID, or the seat ID, or the project ID.
- Selection is held by key. When results change, the selection stays on the same key if it is still listed. Otherwise it clamps to the same index, and if that is past the end, to the last row (Zeron `row_position`, section 10). A late update never moves the selection to a different target silently.
- Enter runs the row whose key is selected at the moment of the key press. Before running, availability is checked again against the current snapshot. If the target seat is gone or the check now fails, nothing runs, the palette stays open and the row turns unavailable with the new reason ("Seat was removed", "Seat is offline").
- Holding Enter runs once. Key repeat never runs a second row (Zeron's Enter latch, section 10).
- IME: while a composition is active, Return commits the composition and runs nothing, and Escape cancels the composition and does not close the palette. Marked text is underlined in `text`, and the candidate window anchors at the caret.

## 8. Keyboard

| Key | Action |
| --- | --- |
| Up / Down, Ctrl-P / Ctrl-N | Move selection by one row, wrapping at the ends. Section headers and Info rows are skipped. |
| Page Up / Page Down | Move 8 rows, no wrap. |
| Return | Run the selected row (section 7.3). |
| Escape | Close (section 2). |
| Backspace on empty query | Leave project scope (6.4). |
| Tab / Shift-Tab | Nothing. Focus is trapped in the palette. |
| Cmd-K | Close. |

- The selection scrolls into view. When the first row of a section is selected, its header scrolls in with it, and the very first row scrolls the list to the top.
- Left, Right, Home, End and Cmd-A edit the query as in any macOS text field.

## 9. Tokens and contrast

All values come from workbench section 3. Contrast ratios were computed from the hex values in 3.1 on 2026-10-21.

| Element | Token | Dark ratio | Light ratio |
| --- | --- | --- | --- |
| Palette fill | `raised` | n/a | n/a |
| Palette edge | shadow, plus 1 px `border` in light | n/a | n/a |
| Query, row labels | `text` on `raised` / `selected` | 14.42 / 12.10 | 17.72 / 13.71 |
| Section headers, context, footer hints | `text_muted` on `raised` / `selected` | 6.63 / 5.57 | 7.73 / 5.98 |
| Placeholder, unavailable rows, reasons, ages, count | `text_faint` on `raised` / `selected` | 6.09 / 5.11 | 6.32 / 4.89 |
| Match highlight | `accent` 600 on `raised` / `selected` | 6.05 / 5.08 | 6.39 / 4.95 |
| Selection bar (non-text) | `accent` on `selected` | 5.08 | 4.95 |
| Keycap text | `text_muted` on `hover` | 6.11 | 6.49 |
| Seat glyph, Running | `status_running` on `raised` / `selected` | 9.76 / 8.19 | 6.79 / 5.26 |
| Seat glyph, Waiting and Stale | `status_waiting` on `raised` / `selected` | 10.18 / 8.54 | 6.68 / 5.17 |
| Seat glyph, Failed | `status_error` on `raised` / `selected` | 6.15 / 5.16 | 6.57 / 5.09 |
| Seat glyph, You | `status_human` on `raised` / `selected` | 8.24 / 6.91 | 6.07 / 4.70 |

- Lowest text pair: `text_faint` on `selected` in light, 4.89:1. It passes 4.5:1.
- **Increase Contrast.** `text_faint` becomes `text_muted` and `border` becomes `border_strong` (workbench C8). The palette's outer edge then uses a 1 px `border_strong` in both themes, at least 3.78:1 dark and 4.25:1 light on `raised`.
- **Reduce Motion.** Opening is instant. Otherwise opening is at most 120 ms ease-out on opacity only. Selection changes are always instant.

## 10. References

All screens were found with `search_screens` (platform `web`) on 2026-10-21, inspected from high-resolution downloads, and are cited by canonical URL only. Each Mobbin row names the query that returned it. Mobbin search results vary between runs, so a query is provenance, not a guarantee that a re-run returns the same screen. Seven screens (Vapi, Supabase, Gumloop, Mintlify, Langdock, Framer, Laravel Cloud) came back for their query in my re-run at 15:08Z to 15:12Z and in the reviewer's re-runs. In a later run at 15:40Z, Q2 still returned Framer, and Q4 returned neither Laravel Cloud nor Mintlify. Render and Braintrust came back for Q2 in my 15:08Z re-run but not in my 15:40Z run or the reviewer's 3 runs. Their URLs resolve and I inspected both images, so they stay, marked as varying.

Queries:
- Q1: "command palette with grouped actions and recent items and keyboard shortcuts"
- Q2: "command palette showing no results for the typed query"
- Q3: "command palette with a typed query and highlighted matching characters in results"
- Q4: "command menu with a disabled action that explains why it is unavailable"

| Topic | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Dark palette, inline context, footer | [Vapi](https://mobbin.com/screens/593d7acd-2e16-4365-bcd6-02ce52f48f3b), Q1. A dark palette over a dimmed app: "Search pages..." field, Actions, Recent and All Pages sections, rows with an icon, a label and a muted group after it, a `⌘ O` keycap, and a footer with navigate and select hints plus "14 results". | Context inline after the label, keycaps on the right, key hints on the left of the footer and the result count on the right. | The dimmed backdrop (Hull has no scrim), the dash separator (Hull uses "·") and a long flat page list. |
| Light palette, sections, follow-up ellipsis | [Supabase](https://mobbin.com/screens/9b4725f5-e038-4fc7-98ad-64a59f74b4d7), Q1. A light palette with "Run a command or search...", Shortcuts, Queries and Actions sections, a soft gray selected row and `⇧N` style keycaps. | The quiet neutral selected fill in light, and "…" on actions that open something else ("Switch project...", "Create..."). | Uppercase section headers (C13). |
| Actions before entities | [Gumloop](https://mobbin.com/screens/e9e0911a-09a4-4c72-bb98-6ac9357fa590), Q1. "Type a command or search..." with a `⌘K` keycap, action rows first (the selected "New Chat" shows "Open ↵" on the right), then Agents and Teams sections. | Actions above entity sections for an empty query, and an inline one-line description after a label. | Colored avatars and app icons. |
| Esc keycap in the field, footer | [Mintlify](https://mobbin.com/screens/7c7ad31f-9dfe-4be7-83d7-6002fe31d4d0), Q3 (also returned by Q4). Typed "Automate", an "ESC" keycap at the right of the field, Dashboard and Pages sections, and a footer with Select and Open hints. | The esc keycap in the open field, and the footer of key hints. | Two-line rows (Hull rows are one line) and the lack of match highlighting in this screen. |
| Match highlight | [Langdock](https://mobbin.com/screens/9c45e8ef-bc96-4b1c-bd22-f49b9118a7c3), Q3. Typed "design": Agents 0, Workflows 0, Chats 3, with the matched word highlighted in titles and snippets and a muted age after each title. | Highlighting the matched text so the reason for a hit is visible, and the age as quiet metadata. | The yellow highlight fill (Hull uses `accent` text at 600) and empty sections shown with 0 (Hull drops them). |
| No results with recovery | [Framer](https://mobbin.com/screens/751c1eff-cb95-4ae8-b0c1-c1eefe6cd0ea), Q2. A search for "Mobbin" with a centered "No Results" title, a hint that names what else to try, and a "Close" button. | Title, then one hint line, then one recovery action. | It is a page-level empty state, not a palette. |
| No results, reset action | [Render](https://mobbin.com/screens/0da9bd06-539f-41e1-aa94-a8c78368e69a), Q2 (varies between runs). "No matching results" with a hint about typos and a "Reset search" button, plus "Close search" with an ESC keycap in the search bar. | The recovery action that clears the search: Hull's "Clear search" row. | The filled black primary button. |
| No results, anti-pattern | [Braintrust](https://mobbin.com/screens/1cbf7e31-e15f-4bf1-84f2-d4be68909422), Q2 (varies between runs). A palette with the query "slmobbin" and only "No results found" in muted text at the top of a tall empty panel. | Nothing. It shows why Hull's empty state names the query, says what can be searched and offers one action. | All of it. |
| Unavailable with a reason | [Laravel Cloud](https://mobbin.com/screens/016b0a68-b452-4f78-8b56-f529f2715d7e), Q4. A Commands page where "Run command" is disabled and the line under it says commands can't run while the environment is hibernating, followed by a "Wake up environment" link. | The disabled action keeps its place and its reason is one plain sentence. Hull lists the recovery as its own action. | A full page for one disabled control. |
| Palette, both themes | Zeron `action-search.png`, `light.png`, `tabs-empty-state.png` and `tabs-commands-no-results.png`, already on the workbench board (section 9) | Overall proportions, quiet surfaces, keycap footer. | The tab row. |

Code studied:
- **Zeron** (MIT) [`crates/ui/src/shell/command_palette.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/shell/command_palette.rs) at `911ec56e`. Taken as behavior: hover moves selection on pointer motion only (`hover_command`), selection held by row key with an index fallback (`row_position`), wrapping arrow movement that brings a section header into view (`move_palette_selection`), an Enter latch so a held key runs once (`EnterPress`), every query word must be contained (`matches_query`), and keycaps rendered from the live keymap (`command_shortcut`). If ui.impl ports code from it, attribute it in `docs/PROVENANCE.md`.
- **cmdk** (MIT) [README](https://github.com/pacocoursey/cmdk/blob/dd2250ed608443e8f32bafc5fa2d1d07a3746aa3/README.md) at `dd2250ed`. Taken: keywords as aliases that can match and affect rank, the `loop` option for wrapping arrows, and nested pages where Backspace on an empty query goes back (used for project scope).
- **Zed** (GPL) `crates/command_palette/src/command_palette.rs` at `5adae449`, studied only, no code copied. Confirms two choices: previously used commands sort ahead of the rest by last use, then count (`CommandUsage`), even when a query is typed, and action names are shown humanized. Hull uses recent use only as a tie-break inside its match tiers, so a better text match is never pushed down by habit.

Not cited:
- Superhuman Mail (`85dc5994`), Dovetail (`3cb62c26`) and Stripe (`832c87e4`): not returned in my 15:08Z re-run of Q1, Q3 and Q4. The reviewer's runs did return Superhuman (Q3) and Stripe (Q4), so this is run-to-run variation, not a bad source. They are left out because the cited screens already cover the same patterns.
- Hashnode (`6ca7656c`): came back for Q2 but shows an empty editor with a "/" commands hint, not a no-results state.

## 11. Visual acceptance checklist (U3)

These rows extend workbench section 8 and are graded the same way, from real native screenshots in both themes at 1280 x 800 unless stated.

| # | Check | Pass rule |
| --- | --- | --- |
| C15 | Placement | Width 560, top at 18% of window height, centered. At 760 x 480 the palette fits (max height 378 px) with nothing clipped. |
| C16 | Alignment | Magnifier, section headers, row icons and footer hints share one left edge, 12 px from the palette edge, measured to ±1 px at 2x. |
| C17 | Rows | Rows are 32 px, headers 24 px, field 44 px, footer 32 px. Right slots end at one x. Context truncates before the label, and the right slot never clips. |
| C18 | Selection | Exactly one highlighted row, with `selected` fill and the 2 px `accent` bar. Pointer resting over a list that scrolls under it does not move the selection. |
| C19 | Match highlight | In a query capture, matched label characters are `accent` 600, nothing else is highlighted, and keyword-only matches show no highlight. |
| C20 | Shortcut hints | Every keycap shown matches a registered binding, and actions without a binding show none. |
| C21 | Unavailable | A searched unavailable action shows `text_faint` label and its reason, sorts after runnable rows, stays selectable, swaps the footer hint for "Unavailable: {reason}" while selected, and Enter on it runs nothing and keeps the palette open. With an empty query no unavailable action is suggested. |
| C22 | No results | Query, hint line and a selected "Clear search" row, footer kept, list area at least 120 px tall. |
| C23 | Keyboard path | Recorded: Cmd-K opens with the first row selected, Down and Up wrap and skip headers, Return runs, Escape closes, and focus returns to the element that had it with its ring visible. The same path with the terminal focused is deferred to U6a (no terminal exists before it) and graded there. |
| C24 | Terminal isolation | Deferred to U6a and graded there, since `main` has no terminal or PTY before U6a. Rule: with the terminal focused under human control, Cmd-K opens the palette, no key typed into the palette reaches the PTY, and the closing Escape or Return is not replayed into it. |
| C25 | Stale result | With a seat selected in the palette and that seat removed or gone Stale in the fixture, Return runs nothing and the row shows the new reason. Shown by a test plus one capture. |
| C26 | Enter once | Holding Return runs the selected action once. Shown by a test. |
| C27 | IME | While composing, Return commits the text without running a row and Escape cancels the composition without closing. Shown by a test. A native capture is added only if an input method is already installed. Owner settings are not changed for it. |
| C28 | Project scope | The switcher opens the palette with the "Projects" chip, only projects listed, current one marked. Backspace on an empty query removes the chip. |
| C29 | States | Captures of no project, no seats, disconnected and Stale seat each show the reasons from 6.5. |
| C30 | Contrast and Increase Contrast | Ratios match section 9. With Increase Contrast on, unavailable rows use `text_muted` and the palette edge is `border_strong`. |

Captures to attach to the U3 PR: empty query, query "qa", query "take" with an unavailable row selected, query "zzq", project scope, the 760 x 480 window, and a grayscale copy of the "waiting" query. Each in dark and light. Plus one keyboard recording covering the U3 half of C23, and one short recording (or a scripted pointer test) for the resting-pointer rule in C18.
