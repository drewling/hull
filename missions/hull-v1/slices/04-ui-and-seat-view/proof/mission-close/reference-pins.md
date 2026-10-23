# Mission close: pinned references

Owner: design.designer. Date: 2026-10-23. Prep for the [side-by-side checklist](../../../../../../docs/design/mission-close-visual-checklist.md). This file only pins what each Hull surface is compared against. It grades nothing.

## Versions

| Reference | Pin | How checked |
| --- | --- | --- |
| Zed app | 1.25.2 (stable, released 2026-10-21) | installed app version, zed.dev stable releases page |
| Zed source | tag `v1.25.2`, commit `d25fa01` | read-only shallow fetch. GPL, so numbers only, no code or images copied |
| Zeron app | 0.2.119 | installed app version |
| Zeron fixture screenshots | `c04487045e5f` (v0.2.119) | read-only clone. `origin/HEAD` `dfc38967` is one commit later, cloud and edge only, no UI change |

Zeron is the reference for agent surfaces, through its fixture screenshots. Zed is the reference for general chrome, through the live app (look only). Zed is not re-captured into this repo.

## Reference images per surface

Paths are relative to Zeron `docs/screenshots/` at the pin. Sizes are in points. Appshots frames are 2x exports.

| # | Surface | Zeron image | Size (pt) | Zed reference |
| --- | --- | --- | --- | --- |
| 1 | Title row and chrome | `sidebar-layout/detailed.png` | 1100 x 800 | default window, title bar |
| 2 | Roster | `sidebar-layout/detailed.png`, `compact.png` | 1100 x 800 | threads sidebar |
| 3 | Transcript | `appshots/appshots-transcript-dark-1100.png` | 1100 x 816 | agent panel |
| 4 | Terminal | none | n/a | terminal panel |
| 5 | Control states | `context-usage/near-capacity-light.png`, `remote-measured.png`, `unavailable.png` | 1320 x 880 | none |
| 6 | Command palette | `command-palette/light.png`, `light-search.png`, `tabs-commands-no-results.png` | 1100 x 800 | Cmd-Shift-P |
| 7 | Settings | `appshots/appshots-settings-light-1100.png`, `appshots-settings-dark-1100.png` | 1100 x 816 | settings UI |
| 8 | Banners | none | n/a | offline or error banner |
| 9 | Overlay | `appshots/appshots-chat-light-700.png` | 700 x 816 | none |
| 10 | Empty, loading, no project | `projectless/project-selector.png`, `restored-selection.png`, `send-enabled.png`, `sent-projectless.png` | 1200 x 800 | empty window |
| 11 | Focus ring | none | n/a | keyboard focus in panels |
| 12 | Increase Contrast | none | n/a | system controls |
| 13 | About and Dock | none | n/a | Zed About |
| 14 | Work, inbox, routines | `todo-panel/collapsed-headline.png`, `done-compact.png`, `expanded-folded.png`, plus sidebar sections | 926 x 210 | none |

## Numbers read at the pins

These are for the fixed comparisons. They do not change any Hull target. The wave notes stay the source for Hull numbers.

Zeron, measured from the fixture PNGs:

- Sidebar width differs by fixture: 310 in `sidebar-layout/`, 256 in `appshots/`, 251 in `command-palette/`. There is no single Zeron sidebar width to match. Compare structure, not width.
- No full-width title divider in any of the four frames checked. The title row sits on the pane background. Check 1 (one divider line) is therefore a Hull rule backed by Zed, not by Zeron.
- Dark sidebar fill is rgb 24, main pane rgb 13, selected row rgb 47. The selected row is a fill only, with no stroke or accent bar.
- Selected row height is 29 compact and 45 detailed, with an 8 pt inset from the sidebar edge.
- Light palette frame: sidebar rgb 232, 232, 234, main rgb 243, 243, 245.

Zed 1.25.2, from `assets/settings/default.json` and `crates/ui/src/utils/constants.rs`:

- macOS title bar height is 1.75 rem with a floor of 34 pt.
- Default UI font size 16, buffer font size 15.
- Panel default widths: project panel 240, threads sidebar 300 (left), outline panel 300, git panel 360, collaboration panel 240.
- Project panel indent 20.

## Gaps

- Surfaces 4, 8, 11, 12 and 13 have no Zeron image. They are graded against the live Zed app and macOS standards only.
- Surface 9 has no Zeron overlay frame. The 700 pt chat frame is the closest narrow layout.
- Surface 5 control states (Agent, You, Waiting, Stale, Error) have no one-to-one Zeron frame. `context-usage/` covers the status and capacity pattern only.
