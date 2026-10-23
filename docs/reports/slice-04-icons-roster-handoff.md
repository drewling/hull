# Slice 04 hand-off to ui.impl: icons, roster labels, realistic fixture

From design.designer, 2026-10-22. Source of truth: [workbench brief](../design/slice-04-workbench.md) sections 3.4, 4 and 10.3, in PR #132. The owner accepted these through advisor-lead and main.lead.

## 1. Icons (brief 3.4)

- Set: Lucide, tag `1.61.0`, ISC. Raw files: `https://raw.githubusercontent.com/lucide-icons/lucide/1.61.0/icons/{name}.svg`. License: `https://raw.githubusercontent.com/lucide-icons/lucide/1.61.0/LICENSE`.
- Vendor into `crates/app/assets/icons/{name}.svg`. Change only `stroke-width="2"` to `stroke-width="1.5"`. Add `crates/app/assets/icons/LICENSE.lucide`.
- Render at 16 x 16 logical px through a GPUI `AssetSource` and `svg().path(...)` with `text_color`. Color: `text_muted` at rest, `text` on a selected row or pressed control, `text_faint` when unavailable.
- Status glyphs: copy `docs/design/assets/status/{running,waiting,idle,failed,stale,you}.svg` to `crates/app/assets/status/`. Color them with the status tokens. They replace the font glyphs, including the thin "x" for Failed.
- PROVENANCE: the row is in PR #132. Add a ported-files line when the SVGs land.

| Use | Lucide name |
| --- | --- |
| Palette search field | `search` |
| Project switcher, open group header | `chevron-down` |
| Collapsed group header, collapsed tool call | `chevron-right` |
| Project rows, recent projects, no-project state, Switch project… | `folder` |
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
| Error block, failed banner | `circle-alert` |
| Runtime disconnected banner | `wifi-off` |

## 2. Roster status label (brief 4)

- Show the status word only for Waiting, Failed, Stale and You. Running and Idle rows show the glyph alone.
- Keep the word in the row tooltip and accessibility label for every status.
- The palette seat row keeps "{pod} · {status}" unchanged.
- A Running or Idle row with a label fails C12.

## 3. Realistic default fixture (brief 10.3)

This is the default for `--capture-fixture populated` and `--capture-fixture disconnected`. The 1 to 1,000 generated roster requires explicit `--seat-count N` with `--capture-fixture` and an isolated scratch `--data-dir`; C14 is graded at 100. Project "Hull". Pod order: main, design, core, ui, review, then Ungrouped last.

| Order | ID | Name | Pod | Status | Age | Held |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | seat-lead | lead | main | Running | 12s | 0 |
| 2 | seat-architect | architect | design | Idle | 18m | 0 |
| 3 | seat-researcher | researcher | design | Running | 40s | 0 |
| 4 | seat-designer | designer | design | Waiting | 3m | 0 |
| 5 | seat-impl-core | impl | core | Running | 4s | 2 |
| 6 | seat-impl-2 | impl-2 | core | Failed | 7m | 0 |
| 7 | seat-qa | qa | core | Running | 1m | 0 |
| 8 | seat-impl-ui | impl | ui | You | 2m | 0 |
| 9 | seat-reviewer | reviewer | review | Idle | 1h | 0 |
| 10 | seat-provider-smoke | provider-smoke-20261021-a3f9 | none | Stale | 3h | 0 |
| 11 | seat-docs-writer | docs-writer | none | Idle | 2d | 0 |
| 12 | seat-release-notes | release-notes | none | Running | 22s | 0 |

## 4. Merge gate for this PR

- Before (origin/main) and after (PR head) captures go inline in the PR body: light and dark 1280 x 800, plus 760 x 480, next to Zeron `sidebar-layout_compact.png` and `command-palette/action-search.png` at `911ec56e`.
- I build the head and grade it natively. Rows are Pass, Fail or Not graded, with no Partial.
- The rows I will check first: C10 grayscale, C12 labels, glyph ink 8 px plus or minus 1 in a 16 px slot, icon stroke weight against 13 px text, and middle truncation of row 10.
