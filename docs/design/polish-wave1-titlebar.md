# Polish wave 1: one title row

Owner: design.designer. Date: 2026-10-23. Builder: ui.impl, as one small U3 row. Grade: native, Pass or Fail per row of the table in section 4.

## 1. Problem on main 5bf3ee9

The top of the window has three unrelated heights. The sidebar project header is 56 pt with a 24 pt top pad (divider at 55 pt), the rail project switcher is the same, and the detail header is 48 pt (divider at 48 pt). The traffic lights use the GPUI default position, which puts their center at 15.5 pt, so nothing in either header lines up with them. The leading inset for hidden or rail layouts is a flat 80 pt from the pane edge, which leaves the rail title at 128.5 pt from the window edge.

## 2. Targets

| Token or rule | Value | Source |
|---|---|---|
| `TITLEBAR_HEIGHT` | 38 pt, one row across the whole window: sidebar, rail and detail | Zeron `theme.rs` |
| `TITLEBAR_TOP_PAD` | 4 pt top-only padding, so row content centers at 21 pt | Zeron `theme.rs` |
| Traffic lights | `TitlebarOptions::traffic_light_position = point(px(14.), px(14.))`. The 14 pt lights then center at 21 pt and span about 14 to 73.5 pt | Zeron `lib.rs` |
| Leading inset, windowed | 88 pt from the window's left edge for title-row content in a pane that starts at the window edge | Zeron `shell.rs` `titlebar_cluster_start` |
| Leading inset, fullscreen | 12 pt from the window's left edge (the lights are hidden). Read `window.is_fullscreen()` at render (present in GPUI 0.2.2 and gpui-pre 0.3.9) | same |
| Divider | one 1 px `theme.border` line at y = 38 pt under the whole row. No other rule above it | Zed and Zeron both draw one line |
| Drag | empty parts of the title row must drag the window, and a double-click on empty row space zooms. Build on the toolkit T2 selects, gpui-pre 0.3.9 with gpui-kit 0.8.0: its macOS backend implements `Window::start_window_move` (through `performWindowDragWithEvent`) and `Window::titlebar_double_click`, and the `app_owns_titlebar_drag` window option hands the whole titlebar to the app. ui.impl proves native drag and double-click on that toolkit in the on-screen pass. Historical note: on the earlier pin, GPUI 0.2.2, `start_window_move` and `WindowControlArea::Drag` had no macOS implementation, so nothing here relies on that pin | gpui-pre 0.3.9 `src/window.rs`, `src/platform.rs`. gpui-pre-macos 0.3.9 `src/window.rs` |

Zed uses 34 pt (`platform_title_bar_height`, minimum 34) with a 78 pt inset on the macOS 26 SDK. gpui-component 0.8.0 `title_bar.rs` uses 34 pt with an 80 pt inset (12 pt in fullscreen) and lights at (9, 9). Hull keeps Zeron's 38 and 88 on either toolkit, because its detail row has to hold a 28 pt Control button and a 20 pt status tag (wave 3) with room to breathe. If T2 adopts gpui-component's `TitleBar`, set its height, inset and light position to these values rather than taking its defaults.

## 3. What goes in the row

| Layout | Sidebar or rail part of the row | Detail part of the row |
|---|---|---|
| Wide, sidebar shown | Project switcher text starts at 88 pt (12 pt fullscreen). Today's separate 56 pt project header is removed, and the roster starts right under the divider | Seat title row as today, 16 pt from the detail edge (264.5 pt from the window edge) |
| Wide, sidebar hidden | none | Seat title starts at 88 pt (12 pt fullscreen) |
| Rail, below 960 pt | Empty title row over the 48 pt rail. The rail's project initial becomes the rail's first row under the divider | Seat title starts at 88 pt windowed, which is 40 pt from the detail edge. Fullscreen: 16 pt from the detail edge (64 pt) |
| No project, loading, no seats | Same row and divider, project text or empty | Empty, still draggable |

The disconnected banner moves directly under the title row, full width of the main region, with its text 12 pt from the pane edge in every layout. It no longer needs a traffic-light inset, so `traffic_light_safe_leading_padding` can go once the row owns the inset. Detail header content (title, meta, pill, cost, Control) keeps its current order. Chip cleanup is wave 3, not this row.

Keep it to tokens plus one helper for the leading inset. No new components.

## 4. Acceptance

Capture the PR head and its main base with `docs/scripts/ui-capture`: light and dark at 1280 x 800 and 760 x 480, 2 runs with identical hashes. Fullscreen needs one on-screen pass with a lead GO. Measurements are in points at 2x.

| # | Check | Pass when |
|---|---|---|
| 1 | One divider | the row's bottom border is at 38 pt in the sidebar, rail and detail, in all four configs. No line at 48, 55 or 56 pt |
| 2 | Lights centered | red light center at 21 pt, within 0.5 pt |
| 3 | Content centered | the seat title, project text, pill and Control are each vertically centered at 21 pt, within 1 pt |
| 4 | Inset, windowed | wide-hidden title and rail title start at 88 pt from the window edge. Sidebar project text starts at 88 pt. Wide-shown seat title stays at 264.5 pt |
| 5 | Inset, fullscreen | wide-hidden title and sidebar project text start at 12 pt. Rail title starts at 64 pt |
| 6 | Banner | disconnected banner sits under the divider, text at 12 pt from the pane edge, never under a light |
| 7 | Drag and zoom | on the T2 toolkit, drag on an empty part of the row moves the window and a double-click zooms (on-screen pass). A build still on GPUI 0.2.2 that cannot drag is a Fail, not Not graded |
| 8 | No regressions | palette, focus ring, Tab paths, Cmd-\ and Cmd-1/2 behave as on main |

## 5. Sources

Read 2026-10-23, look only. Copying MIT or Apache code is allowed with the required legal notices kept once, with no per-item ledger (owner, 07:33, #265). Zed is GPL, so only its numbers are cited here.

- Zeron [c044870](https://github.com/zeronsh/zeron/tree/c04487045e5f934818ab21bf5b7b7fbed16ef3d6) (MIT): `crates/ui/src/theme.rs` (`TITLEBAR_HEIGHT`, `TITLEBAR_TOP_PAD`), `crates/ui/src/shell.rs` (`titlebar_cluster_start`, `titlebar_spacer_width`), `crates/ui/src/lib.rs` (traffic light position).
- gpui-component [47ae1ef](https://github.com/longbridge/gpui-component/tree/47ae1eff3a070d24c25ec223d2b619aef167b787) (Apache-2.0): `crates/component/src/title_bar.rs`. Published crate gpui-component 0.8.0: `src/title_bar.rs` (`TITLE_BAR_HEIGHT` 34, left padding 80 or 12, lights at 9, 9, moves the window with `start_window_move`).
- gpui-pre 0.3.9 and gpui-pre-macos 0.3.9 (Apache-2.0), the toolkit T2 selects with gpui-kit 0.8.0, read from the published crates on 2026-10-23: `Window::start_window_move`, `Window::titlebar_double_click`, `Window::is_fullscreen`, `set_traffic_light_position`, and `WindowOptions::app_owns_titlebar_drag`. The macOS backend implements the move with `performWindowDragWithEvent`. Source alone proves the API exists. Native drag still has to be shown on screen.
- Zed [9e84b06](https://github.com/zed-industries/zed/tree/9e84b066b55bc3609a30dd965075c12255b38b45): `crates/ui/src/utils/constants.rs`. Zed 1.25.2 measured live: divider at 34 pt.
- Hull main 5bf3ee9: `crates/app/src/shell.rs` (`project_header`, `rail_project_switcher`, `detail_header`, `disconnected_banner`, `traffic_light_safe_leading_padding`), `crates/app/src/main.rs`.
