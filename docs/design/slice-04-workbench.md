# Slice 04 workbench visual brief (U2a)

Owner: design.designer. Date: 2026-10-21. Status: proposed visual authority for slice 04, per [PRODUCT.md](../../PRODUCT.md) and the [slice 04 plan](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md) row U2a. It becomes the visual authority when the lead accepts it. ui.impl encodes these values in `crates/app/src/theme.rs` and components. To change a value, change this brief first. The code must not become the only record of a design decision.

Scope: shell, seat roster, seat detail (transcript and terminal), control states and the Cmd-K palette. Work, inbox and routines come later (slices 05 and 06). Their navigation slots are reserved in the layout, but no placeholders are drawn for them.

## 1. Design read

Hull is a quiet, dense tool for watching and steering a team of agents. Its bar is Zed and Zeron: neutral surfaces, one accent, type that carries the hierarchy, almost no chrome, everything reachable from the keyboard. The visual job is to make three things readable in under a second:

1. which seats need me
2. what the selected seat is doing right now
3. whether I or the agent controls its input

Decoration that doesn't serve those three is out. No gradients, glass, shadows on resting surfaces, illustrations, or brand color in the content area.

## 2. Layout

```text
+------------------+--------------------------------------------------------+
| [Project v]  [+] | Seat name   · pod · model         [status]   [Control] |
|------------------|--------------------------------------------------------|
| Seats            | Transcript | Terminal                       cost · age  |
|  pod: core       |--------------------------------------------------------|
|   ● impl     2m  |                                                        |
|   ◐ qa      12s  |   transcript blocks or terminal grid                   |
|  pod: ui         |                                                        |
|   ○ impl  idle   |                                                        |
|  Ungrouped       |                                                        |
|   ✕ helper fail  |                                                        |
|                  |--------------------------------------------------------|
| (later: Inbox,   |  control bar: Observing (read-only) · Take control ⌘⇧T |
|  Work slots)     |                                                        |
+------------------+--------------------------------------------------------+
            Cmd-K palette: centered overlay, 560 wide, top at 18% of window height
```

- **Sidebar**, 248 px default. User can resize it between 200 and 360 px, and the width persists per window. Top: the project switcher, a button showing the current project name that opens a palette scoped to projects. Below it: the Seats section with seats grouped by pod. The "Ungrouped" group always comes last. Group headers can be collapsed. Space below Seats is left for later destinations. It stays empty in slice 04.
- **Main region**: a seat header (48 px), a tab strip (32 px, Transcript and Terminal), the content, and a control bar (40 px) that is always visible when a seat is selected.
- **No seat selected**: the main region shows the project's empty state (section 6).
- **Minimum window**: 760 x 480 px. Below 960 px wide, the sidebar collapses to a 48 px rail of status glyphs. Hovering or focusing a glyph shows the seat name. Cmd-\ toggles the full sidebar as an overlay. Text is never squeezed below its truncation rules.
- **Toggle sidebar at 960 px and wider**: Cmd-\ and the palette's "Toggle sidebar" hide the sidebar completely, and the main region takes the full window width. There is no overlay, no rail, and no darkened divider. Toggling again shows the sidebar at its last width. If focus was in the sidebar when it hid, focus moves to the main region. When it shows again, focus returns to the selected row. The hidden state lasts for the window session. Below 960 px the overlay rule above applies. This matches Zed's left dock toggle (`workspace::ToggleLeftDock`, Cmd-B in [`assets/keymaps/default-macos.json`](https://github.com/zed-industries/zed/blob/main/assets/keymaps/default-macos.json), read 2026-10-22), which hides the dock instead of floating it.
- **Default window**: 1280 x 800 px.
- **Title bar**: native macOS traffic lights with a transparent title bar. The sidebar starts below the traffic lights, and the project switcher sits 28 px from the top. No custom window controls.

## 3. Tokens

All values were checked for contrast (section 8). Colors are sRGB hex. Sizes are logical px at 1x.

### 3.1 Color roles

| Role | Dark | Light | Use |
| --- | --- | --- | --- |
| `bg` | `#0f0f10` | `#ffffff` | main content background |
| `surface` | `#161618` | `#f4f4f5` | sidebar, tab strip, control bar |
| `raised` | `#1c1c1f` | `#ffffff` | palette, menus, popovers (light adds a 1 px `border`) |
| `hover` | `#232327` | `#ebebed` | row and button hover |
| `selected` | `#2a2a30` | `#e2e2e6` | selected row, active tab |
| `border` | `#2a2a2e` | `#e4e4e7` | dividers, hairlines (decorative, no contrast duty) |
| `border_strong` | `#76767f` | `#7a7a83` | input outlines, control edges that carry meaning (at least 3:1 on every fill, including `hover` and `selected`) |
| `text` | `#ececef` | `#18181b` | primary text |
| `text_muted` | `#a1a1aa` | `#52525b` | secondary text, metadata |
| `text_faint` | `#9a9aa3` | `#5f5f68` | timestamps, shortcut hints (still at least 4.5:1) |
| `accent` | `#7c93ff` | `#3651d4` | focus ring, primary button, links, palette match highlight |
| `on_accent` | `#0f0f10` | `#ffffff` | text on accent fill |
| `focus` | `= accent` | `= accent` | 2 px focus ring, 1 px offset |
| `status_running` | `#4ade80` | `#116932` | working |
| `status_waiting` | `#fbbf24` | `#8a4d00` | needs input, held deliveries, stale |
| `status_error` | `#f87171` | `#b42318` | failed, rejected, lost connection |
| `status_human` | `#c4a5ff` | `#7a3fd1` | human control effective |
| `terminal_bg` | `#0a0a0b` | `#fafafa` | terminal grid |
| `terminal_fg` | `#e4e4e7` | `#18181b` | terminal default foreground |

Rules:
- Status colors never stand alone. Each comes with a distinct glyph shape, and the status word is always in the tooltip and accessibility label. Rows show the word for the attention states only (section 4).
- The accent marks focus, primary actions and selection emphasis only. It is never a status color.
- Human control gets its own hue (violet), so it can never be confused with running (green) or focus (blue).
- Terminal ANSI colors: use the standard 16-color mapping from a palette whose 8 normal colors each pass at least 3:1 on `terminal_bg`. ui.impl proposes the 16 values in its PR. I review them against this rule, since an emulator palette isn't a Hull brand decision.

### 3.2 Type

Font: system UI (`.AppleSystemUIFont`, SF Pro) for UI and SF Mono for code and terminal. Using the system fonts keeps startup and binary size down, and avoids font-licensing and bundling work. Zeron names Geist and Geist Mono as its defaults (`crates/ui/src/theme.rs` lines 1205-1208, with a system fallback until bundled). Hull deliberately uses the system fonts in v1. REVISIT if a brand voice is decided.

| Token | Size / line height | Weight | Use |
| --- | --- | --- | --- |
| `type_title` | 15 / 20 | 600 | seat name in header, empty-state headline |
| `type_body` | 13 / 18 | 400 | default UI text, row primary text, transcript prose |
| `type_body_strong` | 13 / 18 | 600 | selected row name, section emphasis |
| `type_meta` | 12 / 16 | 400 | row metadata, timestamps, tab labels |
| `type_label` | 11 / 14 | 600, +0.02em | group headers ("pod: core"), palette section headers. Sentence case, never uppercase |
| `type_mono` | 12.5 / 18 | 400 | transcript code blocks, tool output |
| `type_terminal` | 13 / 1.25 cell | 400 | terminal grid |

Respect the macOS text size setting by scaling all type tokens together. Never set text below 11 px.

### 3.3 Spacing, size, radius, motion

- Spacing scale: 2, 4, 8, 12, 16, 24, 32. Use no other values.
- Row height: seat row 28 px for a single line, and 44 px when it shows a second metadata line (setting, default single-line). Palette row 32 px. Tab 32 px. Button 28 px, compact 24 px.
- Horizontal padding: rows 8 px inside a 4 px inset from the sidebar edge. Main content 16 px. Transcript blocks 16 px side, 12 px between blocks.
- Radius: controls and rows 6 px, palette and popovers 10 px, window content 0 px.
- Icons: 16 px SVG line icons from one set, section 3.4. Status glyphs are Hull-drawn SVGs with 8 px of visible ink (plus or minus 1, measured in a native capture), centered in a fixed 16 px slot. No font characters stand in for icons or glyphs.
- Elevation: only floating layers (palette, menu, tooltip) get a shadow. Dark: `0 8 24 rgba(0,0,0,0.5)`. Light: `0 8 24 rgba(0,0,0,0.12)` plus a 1 px `border`.
- Motion: at most 120 ms ease-out for the palette opening and hover fades, 0 ms for selection changes. With Reduce Motion on, all transitions are instant. Streaming text appears without animation, and there is no blinking except the text caret.

### 3.4 Icons (added 2026-10-22, audit G3)

One SVG line-icon set, [Lucide](https://github.com/lucide-icons/lucide) at tag [`1.61.0`](https://github.com/lucide-icons/lucide/tree/1.61.0/icons) (released 2026-10-21), ISC license. Checked 2026-10-22: every name below returns its SVG at that tag.

- **Why Lucide.** It is a maintained single-style line set on a 24 grid with round caps, which matches the quiet line icons in the Zeron reference. Zeron itself mixes Solar-style UI icons with vscode-symbols file icons. Its `THIRD_PARTY_NOTICES.md` at `911ec56e` records a license only for the file icons, and upstream Solar is [CC BY 4.0](https://icon-sets.iconify.design/solar/), which needs attribution. Lucide's ISC terms are simpler and its provenance is clear, so Hull takes Zeron's look, not its files.
- **Render.** 16 x 16 logical px, `stroke-width` 1.5 (Lucide ships 2), `currentColor`, round caps and joins. Color is `text_muted` at rest, `text` on a selected row or pressed control, `text_faint` when unavailable. Evidence: [stroke 1.5 vs 2 at 16 pt, both themes](../../missions/hull-v1/slices/04-ui-and-seat-view/proof/brief-g4-g3/g3-lucide-stroke-1.5-vs-2.png). At 2 the icons outweigh 13 px body text. At 1.5 they sit at text weight, as Zeron's do (its `magnifer.svg` is 1.5).
- **Assets.** Vendor only the files below, unmodified except `stroke-width="1.5"`, into `crates/app/assets/icons/{name}.svg`, plus Lucide's `LICENSE` as `crates/app/assets/icons/LICENSE.lucide`. Load them through a GPUI `AssetSource` and the `svg()` element (both in GPUI 0.2.2). Record the set, tag and license in `docs/PROVENANCE.md`. Add an icon by adding its file and a row here.
- **Status glyphs stay Hull's own.** Six 16 x 16 SVGs in [`docs/design/assets/status/`](assets/status/) (running, waiting, idle, failed, stale, you), copied to `crates/app/assets/status/`. Shapes differ so grayscale still separates them (C10): [render, both themes and grayscale](../../missions/hull-v1/slices/04-ui-and-seat-view/proof/brief-g4-g3/g3-status-glyphs.png). They replace the font glyphs, including the thin "×" for Failed.

| Use | Lucide name |
| --- | --- |
| Palette search field, "Search seats" | `search` |
| Project switcher, group header disclosure (open) | `chevron-down` |
| Group header disclosure (collapsed), tool-call row (collapsed) | `chevron-right` |
| Project rows, recent projects, no-project state | `folder` |
| Open project… | `folder-open` |
| Toggle sidebar, rail toggle | `panel-left` |
| New, add | `plus` |
| Close, clear search | `x` |
| Show transcript, Transcript tab | `scroll-text` |
| Show terminal, Terminal tab | `square-terminal` |
| Take control | `hand` |
| Hand back control | `undo-2` |
| Pause automatic delivery | `pause` |
| Resume automatic delivery | `play` |
| Review held messages… | `inbox` |
| Stop work… | `circle-stop` |
| Go to next seat that needs you | `arrow-right` |
| Switch project… | `folder` |
| Error block label, failed banner | `circle-alert` |
| Runtime disconnected banner | `wifi-off` |

Keycaps (7.1) stay text. They are key names, not icons.

## 4. Seat roster

Each row shows one primary signal. Everything else is secondary or lives in the detail view.

```text
[glyph] name                 [label]   secondary   age
  ●     impl                           ⏸ 2 held    2m
  ◐     qa                   Waiting               12s
```

- **Primary signal**: the status glyph plus the row's text color, picked by this priority order (first match wins):
  1. Human control is on: violet filled square, "You".
  2. Error or failed: red ✕, "Failed".
  3. Waiting for input or delivery held: amber half-circle, "Waiting".
  4. Running: green filled circle, "Running".
  5. Idle or dormant: hollow circle in `text_faint`, "Idle".
  6. Stale or disconnected: dashed circle in `status_waiting`, "Stale" (overrides 3 to 5 when the data is stale).
- **Status label only when the seat needs a look** (changed 2026-10-22, audit G4). The row shows the status word in `type_meta` `text_muted`, right-aligned before the age, only for Waiting, Failed, Stale and You. Running and Idle rows show the glyph alone: they are the normal case, and a word on every row turned 100 rows into a spreadsheet. The glyph shapes differ in grayscale (section 3.4), so C10 still holds. Every row keeps the full status in its tooltip and accessibility label, and the palette seat row keeps its status word in the context (palette brief 4). Pixel proof, built from the native capture of main by erasing only the Running and Idle labels: [dark, before / after / Zeron `sidebar-layout_compact.png`](../../missions/hull-v1/slices/04-ui-and-seat-view/proof/brief-g4-g3/g4-before-after-zeron-dark.png) and [light, before / after](../../missions/hull-v1/slices/04-ui-and-seat-view/proof/brief-g4-g3/g4-before-after-light.png). After the change the eye goes straight to the Waiting, Failed, Stale and You rows, which is the brief's first job (section 1). It is still denser than Zeron, whose rows carry only a title and an age. That is deliberate: Hull's attention states must be readable without color.
- **Secondary indicators** go right-aligned, in `type_meta` and `text_muted`, at most two:
  - held-delivery count ("⏸ 2 held")
  - "paused" when automatic delivery is paused but you are not in control
  - unknown cost shows nothing in the row. It shows only in the detail view, as "cost unavailable".
- **Age**: time since the last activity ("12s", "2m", "3h"). It refreshes at most once per second for visible rows only.
- **Long names**: truncate at 18 characters at the default 248 px sidebar, in the middle for names that end in an index or ID and at the end otherwise. A status label, when shown, and the age never clip. The full name is in the tooltip and the accessibility label.
- **Selection**: background `selected`, name weight 600. Selection is tied to the seat ID and survives reordering. Rows never move under the pointer while the mouse is pressed.
- **Group header**: `type_label` in `text_muted` with a count ("core · 3") and a disclosure chevron. Collapsed groups still show an amber or red dot when any seat inside them needs attention.
- **Accessibility label and tooltip per row**: "{name}, {primary status}, {secondary}, last active {age}". The primary status is always spoken and shown in the tooltip, including Running and Idle, whose rows show no label.

## 5. Seat detail

### 5.1 Header (48 px)

The seat name is `type_title`, then "· {pod} · {model}" in `type_meta` `text_muted`. On the right:
- a status pill, which is the glyph plus its label, on `surface`
- the cost or usage in `type_meta`, shown as "$0.42", "≈ $0.42 est." or "cost unavailable", never "$0.00" when the cost is unknown
- the Control button (section 5.4)

### 5.2 Status vocabulary

Plain words, and the same words everywhere: Running, Waiting, Idle, Failed, Stale, You.

The detail view breaks these into separate fields. They are never merged into one badge:

| Field | Values |
| --- | --- |
| Lifecycle | Idle, Starting, Running, Waiting for input, Failed, Stopped |
| Delivery | Automatic, Paused (requested), Paused |
| Control | Agent, Taking control, You, Handing back |
| Held | {n} messages held |

The fields appear in a "State" popover opened from the status pill, and in the accessibility description.

### 5.3 Transcript and terminal

- **Tabs**: Transcript and Terminal. Cmd-1 and Cmd-2 switch between them when the detail view has focus. The active tab has a `selected` background with `text` color. Inactive tabs use `text_muted`.
- **Transcript blocks**:
  - message prose is `type_body`
  - a tool call is a single-line summary row (tool name plus a short argument) with a disclosure chevron, collapsed by default
  - tool output is `type_mono` on `surface`, with radius 6 and padding 8/12
  - errors show a red left rule (2 px) and the label "Error"
  - provisional (still streaming) text is `text_muted` until it is committed, then `text`
  - no avatars or chat bubbles, because this is a work log, not a chat
- **Follow latest**: when the user has scrolled up and new output arrives, a "New output ↓" pill appears at the bottom center, on `raised` with `type_meta`. Clicking it or pressing End jumps to the latest output.
- **Terminal**: the full content area on `terminal_bg` with 8 px inner padding. When observing (read-only), the cursor is a hollow block and the control bar explains why typing does nothing. When the terminal has ended, show a centered line "Process ended {time}. Output below is a recording." in `text_muted` above the grid. Never imply the process is still live.
- **Gap or reset**: a full-width divider with "Output gap: {n} lines unavailable" or "Terminal reset" in `type_meta` `status_waiting`.

### 5.4 Control bar and states

The control bar is the one place where control is shown and changed. It sits at the bottom of the detail view, on `surface`, 40 px high. Left: the state text. Right: the actions.

| State | Left text | Right actions | Visual treatment |
| --- | --- | --- | --- |
| Observing | "Observing · read-only" | **Take control** ⌘⇧T, Pause delivery | default |
| Pause requested | "Pausing automatic delivery…" | Cancel | amber glyph |
| Paused | "Automatic delivery paused · agent still running" | Take control, Resume delivery | amber glyph |
| Taking control | "Waiting for the agent to reach a safe point…" | Cancel | spinner glyph, no fill change |
| Blocked | "Can't take control: {reason}" | Retry, Stop work | red glyph, text in `status_error` |
| You | "You have control · automatic messages are held" | **Hand back** ⌘⇧T, Review held ({n}) | 2 px `status_human` top border on the control bar and a 1 px `status_human` inset border around the terminal |
| Lease lost | "Control lost: {reason}" | Take control | red glyph, input disabled |
| Handing back | "Returning control…" | none | spinner |
| Held review | sheet listing held messages: sender, age, reason | Deliver selected, Discard selected, Close | modal sheet, focus starts on the list |

- **Stop work** is a separate action in the header overflow menu. It never appears inside take or hand-back.
- **Human control** is the only state that changes the frame of the content area. The violet edge has to be visible at a glance from across the room. A badge alone is not enough.
- **Nothing implies safety early.** "You have control" appears only after the runtime acknowledges control.

## 6. Shell, empty and error states

| State | Treatment |
| --- | --- |
| No project | Main region centered: `type_title` "No project open", `type_body` "Open a folder to see its seats.", primary button "Open project…" ⌘O, plus a recent-projects list (up to five). The sidebar shows only the project switcher. |
| Loading | Sidebar rows as 3 skeleton bars (`hover` color, no shimmer with Reduce Motion), main region blank. Show nothing for the first 150 ms, so fast loads never flash. |
| Project load error | Main region: `status_error` glyph, "Couldn't load {project}", the reason in `text_muted`, buttons Retry and Choose another project. |
| Project with no seats | Sidebar: "No seats yet" in `text_muted`. Main region: same text plus a one-line explanation of how seats are created. |
| Runtime disconnected | A 28 px banner at the top of the main region, on `surface` with an amber left rule: "Lost connection to the Hull runtime · showing last known state · Reconnecting…". Every seat row goes to Stale. Control actions are disabled with the reason in their tooltip. |
| Seat stale | A Stale glyph on the row, plus a header line "Last updated {age} ago". |

## 7. Command palette

The full U3 spec is [slice-04-palette.md](slice-04-palette.md), with checklist rows C15 to C30. Where it differs from this section (the `esc` keycap in the open field, "↵ Run" in the footer, the selection bar), it wins.

Reference: Zeron's pinned palette (section 9). Hull's adaptations:

- **Size and placement**: 560 px wide, at most 420 px tall, centered horizontally with its top at 18% of the window height. Background `raised`, radius 10, floating shadow.
- **Search field**: 44 px, `type_body`, a magnifier icon, and the placeholder "Search seats and actions". The shortcut hint "⌘K" sits right-aligned in a keycap.
- **Sections**: with an empty query, show "Actions" (the 5 most useful in the current context), then "Seats" (recently selected, at most 5). With a query, show matched Seats then Actions, and drop empty sections. Section headers are `type_label` in `text_muted`.
- **Rows**: 32 px. Icon, label in `type_body`, matched characters in `accent` and weight 600, an optional context line in `text_muted`, and a right-aligned shortcut in keycaps. An unavailable action shows in `text_faint` with its reason on the right ("Seat is offline"), and stays selectable so the reason can be read.
- **Footer**: 32 px, `type_meta`, "↑↓ Navigate  ↵ Open  esc Close" in keycaps (the same pattern as Zeron's footer).
- **States**:
  - Loading: after 150 ms, show "Searching…" in the section header.
  - No results: "No matches for "{query}"" plus a "Clear search" action.
  - Long list: virtualized and scrollable. The selection stays in view.
- **Keyboard**: Escape closes and puts focus back exactly where it was. Results are matched to the selection by ID, so a late result doesn't move the selection.

### U3 native-grade follow-up

The required U3 polish fixes refine the palette rules above:

- The selected-row accent bar is 16 px high, inset 8 px from the row top, 2 px wide, and radius 1 px.
- The panel uses a 1 px `border` without shadow in light appearance. Dark appearance uses the same border plus a shadow. The theme may resolve `border` to `border_strong` only when Increase Contrast is enabled.
- The search field, result content, and footer align 12 px from the panel's outer edge, including its 1 px border.
- Section headings use `text_muted`.
- Opening the palette stores the active roster or sidebar-overlay focus handle. Closing, Escape, and clicking outside restore it without executing a command. The shell focus handle remains the key-event target while the palette is open.
- Unavailable actions explain their state: disconnected runtime uses "Runtime disconnected", an empty project uses "No seats in this project", and "Open project…" lists recent projects or explains that a project must be opened from disk.
- Render no more than 50 seat rows at once. If additional seats match, show one informational row: "{n} more seats. Keep typing to narrow." Filtering applies before this cap.

C17 seat rows follow [palette brief section 3](slice-04-palette.md#3-layout) (Ungrouped rule added there 2026-10-22 in PR #165, U3 polish): the status glyph SVG from 3.4 in its status color in the icon slot, context "{pod} · {status label}" (Ungrouped seats show the status label only), and the age in the right slot, tabular and right-aligned. The glyph slot ships with the Lucide PR. The context and age slot are open item U3-4 in the [visual review](../../missions/hull-v1/slices/04-ui-and-seat-view/proof/visual-review.md#u3-open-items-for-uiimpl-2026-10-22).

Text mocks in this brief use font characters (● ◐ ×) as stand-ins for the status SVGs. The app draws the SVGs.

### 7.1 Keycaps

A keycap is `type_meta` on `hover` with radius 4, 1 px `border`, padding 1/5, `text_muted`. Use macOS glyphs (⌘ ⇧ ⌥ ⌃ ↵ ⎋).

## 8. Visual acceptance checklist

U7b grades every screenshot and recording against these rows. A failing row is a finding. Looking unlike Zed is not a finding.

| # | Check | Pass rule |
| --- | --- | --- |
| C1 | Text contrast | Every text and background pair in both themes is at least 4.5:1. The palette in 3.1 was computed: lowest pair 5.08:1 dark, 4.70:1 light. |
| C2 | Non-text contrast | Focus ring, input outline (`border_strong`), status glyphs and the human-control edge are at least 3:1 against their background. Computed: input outline at least 3.17:1 dark and 3.29:1 light on every fill (`bg` through `selected`); focus on `selected` 5.08:1 dark, 4.95:1 light. |
| C3 | Tokens only | Every color, size, radius and spacing in the screenshot maps to a token in section 3. |
| C4 | Focus visible | Every interactive element shows the 2 px focus ring when focused from the keyboard. A full Tab traversal is recorded at 1280 x 800 and again in rail mode at 760 x 480. Rail path: Tab reaches the rail, Up and Down move between seat glyphs with the ring on the glyph and the name shown as a tooltip, Return selects the seat and moves focus to the detail, Cmd-\ opens the sidebar overlay with focus on the selected row, Escape closes it and returns focus to the rail glyph. |
| C5 | Truncation | Long seat, project and model names follow section 4. The full value is reachable by tooltip and by the accessibility label. |
| C6 | Minimum size | At 760 x 480 every control is reachable and no text overlaps or clips. The rail mode appears below 960 px. At 1280 x 800, Toggle sidebar (Cmd-\ and the palette) hides the sidebar and the main region fills the window. Showing the sidebar overlaid or with only the divider changed is a Fail. |
| C7 | Appearance | Switching the macOS light/dark setting updates the open window live, with no restart. |
| C8 | Increase Contrast | With Increase Contrast on, `border` becomes `border_strong` and `text_faint` becomes `text_muted`. Status remains understandable. |
| C9 | Reduce Motion | With Reduce Motion on, nothing animates except the caret. |
| C10 | Status not color-only | In a grayscale screenshot every status is distinguishable by glyph shape alone. Waiting, Failed, Stale and You rows also show their label. Running and Idle rows show no label, and their status is in the tooltip and accessibility label (section 4). |
| C11 | Human control is unmistakable | The violet frame from 5.4 is visible in a thumbnail-size screenshot (25% scale). |
| C12 | One primary signal per row | No roster row shows more than one status glyph and two secondary indicators. A status label appears only on Waiting, Failed, Stale and You rows. A Running or Idle row with a status label is a Fail. |
| C13 | Copy | Plain wording, sentence case, no em dashes, the status vocabulary from 5.2 only. |
| C14 | Density | At 1280 x 800, at least 20 seat rows are visible in the sidebar without scrolling (header and switcher included). |

## 9. Reference board

All references were inspected on 2026-10-21 from high-resolution downloads. Mobbin images are cited by canonical URL only and are not redistributed. Each Mobbin row names the exact `search_screens` query (platform `web`) that returned it. Every query was re-run at 07:40Z on 2026-10-21 and returned the same screen ID. Screens whose ID did not come back for its original query were dropped.

| Screen family | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Palette, dark | Zeron `action-search.png` in [`docs/screenshots/command-palette/`](https://github.com/zeronsh/zeron/tree/911ec56e412786f706f58b7d0bda5729c9d5d488/docs/screenshots/command-palette) at `911ec56e`, MIT | Centered overlay above a near-black shell, sectioned results, keycap footer (Navigate, Open, Close), quiet neutral surfaces, session sidebar rows with right-aligned muted age ("17m", "1h"). | The chat composer and model chip. |
| Palette, light | Zeron `light.png`, same folder and commit | The same palette in light: soft neutral selected row, keycap shortcut hints in the search field and rows. | The Geist font (Hull uses the system font). |
| Palette, empty query | Zeron `tabs-empty-state.png`, same folder and commit | "Quick Actions" with right-aligned shortcuts above "Recent Threads" with a context line and age. This is the model for Hull's Actions then Seats order. | The All/Threads/Commands/Files tab row (Hull has no palette tabs in v1). |
| Palette, no results | Zeron `tabs-commands-no-results.png`, same folder and commit | A centered "No results" title with a one-line hint of what can be searched, the footer kept visible. | The tab row. |
| Theme scale | Zeron [`crates/ui/src/theme.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/theme.rs) lines 832-842 and [`typography.rs`](https://github.com/zeronsh/zeron/blob/911ec56e412786f706f58b7d0bda5729c9d5d488/crates/ui/src/typography.rs) lines 125-126, same commit | Spacing steps 4/8/12/16, control radius 6, panel radius 10, code 12.5 px and terminal 13 px. Hull adopts this proven scale at the same density. | Its color values: Hull's are its own, computed for contrast. |
| Seat roster with status | [Relevance AI agent queues](https://mobbin.com/screens/6c62e0a6-d7f5-4a76-9b03-d4300cc2996c). Query: "background agents list with running status beside selected agent conversation". Shows a queue sidebar with an open status menu (Active, Pause, Cancel). | Sidebar grouped into collapsible Ongoing and Finished sections, a dot plus word ("Active") right-aligned per row, a secondary count line ("0 in queue"), and a status menu where each option explains itself (Pause: "Stops agent from processing queue items."). | Display-size titles, the purple primary button. |
| Roster plus detail, list density | [Lemni agents](https://mobbin.com/screens/9d3222df-45d9-4c8d-a41c-98c63dd7608c). Same query. Shows an agents list beside one agent's instructions and an actions panel. | A compact agent list with right-aligned muted status ("Disabled"), long names truncated with an ellipsis, a selected row on a neutral fill, the detail beside the list, and a plain disabled-state explanation ("Agent is disabled"). This is the model for the control bar's left text. | Four columns, upgrade and tutorial cards. |
| Session sidebar | [Devin sessions](https://mobbin.com/screens/18d1bd78-44e9-45b6-bd04-ac48dbf7244a). Query: "take control of the browser from the AI agent banner". Shows a home screen with a Recent sessions sidebar and a new-session prompt. | A recent-sessions list with a short status line under each name ("PR is ready") and an unread dot. | The prompt-tips banner and getting-started checklist. |
| Terminal in a work surface | [Bolt.new code and terminal](https://mobbin.com/screens/38707e43-1f98-49b6-9d21-7c607db610d3). Query: "embedded terminal shell pane inside app with command output". Shows chat on the left and a code editor with a Bolt/Terminal bottom panel on the right. | The terminal as a tab beside other views in one pane, a dark mono grid with a muted timestamp prefix. | The IDE file tree. |
| Run detail | [Browserbase running agent](https://mobbin.com/screens/38e3e1bc-2a5c-4f7b-aa64-00ab6f736224). Query: "running AI agent run detail with tool event timeline and stop button". Shows a run with a "Running" pill, elapsed time, a timestamped Prompt/Reason/Tool event list, detail cards and "Run in progress". | Status, timeline and an explicit Stop that is separate from other actions. | Treating it as evidence for safe takeover. |
| Palette, shortcut hints | [Replit command palette](https://mobbin.com/screens/9bfad190-392c-4ad0-ba1b-6475cd1bd0d8). Query: "command palette with shortcut hints over a code workspace". Shows a tall overlay with project breadcrumb, action rows with descriptions and keycaps, and a Tools section. | Contextual rows with a one-line description and right-aligned keycaps over a visible workbench. | Web chrome, a list too long to scan. |

Rejected after inspection:
- [WRITER agents](https://mobbin.com/screens/a2cf521c-d760-421c-8cf1-c80d312d3dd8). Query: "background agents list with running status beside selected agent conversation". Shows a sortable agents table with an uppercase header row and a status filter. Rejected: it is a static table, not a live roster, and its uppercase labels conflict with C13.
- [PlanetScale console](https://mobbin.com/screens/a1fa1590-52b6-4554-b83c-03e998fe6537). Query: "embedded terminal shell pane inside app with command output". Shows an empty dark console with a branch picker. Rejected: no output, gap or ended states to learn from.
- Plain AI agent (`284e6b56`) and Emergent (`0d515547`) were dropped because their IDs did not come back for their original queries on the 07:40Z re-run. Plain did appear for a different query, but its original provenance could not be shown, so it stays out.

**Takeover gap:** no inspected screen shows an agent's input being taken over by a human with the agent paused at a safe point. The control states in 5.4 are Hull's own design, derived from the [seat view research](../research/seat-view-takeover.md). The recorded native run in U7b is what proves them, not a reference.

## 10. Hand-off to ui.impl

1. **Encode section 3 as a typed `Theme`.** It has light and dark instances and an `increase_contrast` flag, and it follows the system appearance live. Components never use literal colors or sizes.
2. **Build in this order.**
   - Shell plus sidebar plus the states in section 6.
   - The palette (section 7).
   - Seat detail with the control bar on fixture data (section 5).
3. **Fixture data must cover every state in sections 4 to 6**, so each one can be screenshotted. Two rosters (changed 2026-10-22):
   - **Realistic capture fixture.** Explicitly pass `--capture-fixture populated` or `--capture-fixture disconnected` to show the 12 seats below. Every capture for a PR uses it, so screenshots look like a real team rather than a test grid. It covers every primary status, a held count, the same name in two pods, an Ungrouped group and a long name. Fixture mode requires an existing scratch `--data-dir` outside Application Support/Hull, starts no Runtime and writes nothing.
   - **Stress roster.** Add `--seat-count N` (1 to 1,000) to an explicit fixture state to use the generated roster. Use it only when density, overflow or the palette cap is in scope (C14, the 50-row cap). C14 is graded at `--seat-count 100`.
   - The project is "Hull". The no-project screen lists recent projects Hull, OpenRig and jcode. The disconnected screen marks every seat Stale, as now.

   | Order | Name | Pod | Status | Age | Held | What it exercises |
   | --- | --- | --- | --- | --- | --- | --- |
   | 1 | lead | main | Running | 12s | 0 | plain running row, no label |
   | 2 | architect | design | Idle | 18m | 0 | idle row, no label |
   | 3 | researcher | design | Running | 40s | 0 | |
   | 4 | designer | design | Waiting | 3m | 0 | attention label |
   | 5 | impl | core | Running | 4s | 2 | held count on a running row ("⏸ 2 held") |
   | 6 | impl-2 | core | Failed | 7m | 0 | attention label, red glyph |
   | 7 | qa | core | Running | 1m | 0 | |
   | 8 | impl | ui | You | 2m | 0 | human control, same name as row 5 in another pod |
   | 9 | reviewer | review | Idle | 1h | 0 | |
   | 10 | provider-smoke-20261021-a3f9 | none (Ungrouped) | Stale | 3h | 0 | long name, middle truncation, stale label |
   | 11 | docs-writer | none (Ungrouped) | Idle | 2d | 0 | day age |
   | 12 | release-notes | none (Ungrouped) | Running | 22s | 0 | |

   Pods appear in this order: main, design, core, ui, review, then Ungrouped last. Seat IDs stay stable (`seat-lead`, `seat-impl-core`, `seat-impl-ui` and so on) so selection tests can name them. Screens still to come keep their own fixture rows:
   - every control-bar state (section 5.4)
4. **Screenshots.** Every UI PR follows the [UI merge gate](../../missions/hull-v1/slices/04-ui-and-seat-view/PLAN.md#ui-merge-gate-added-2026-10-22): before and after captures inline in the PR body, both themes at 1280 x 800, plus 760 x 480 when layout changed, on the realistic default fixture. I grade the native build against section 8 before merge and record findings in `missions/hull-v1/slices/04-ui-and-seat-view/proof/visual-review.md`.

Unverified: no Hull UI exists yet. Every contrast number is computed from the token values (WCAG 2.2 relative luminance), not measured on rendered pixels. U7b re-checks the rendered screenshots.
