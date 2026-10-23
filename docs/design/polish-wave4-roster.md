# Polish wave 4: roster rows with one right slot

Owner: design.designer. Date: 2026-10-23. Builder: ui.impl, as one small U3 row, after waves 2 and 3. Grade: native, Pass or Fail per row of the table in section 4.

## 1. Problem on main 84ed637

`seat_row` lays out up to five things in a 28 pt row: status glyph, name, status word, "n held", and a 28 pt age column. On an attention row with held messages that is three right-hand columns, so the right edge is ragged and the eye has no fixed place to look. Other gaps against the brief and the references:

- Rows touch, with no gap, so selected and focused fills merge into neighbors.
- No mouse hover fill. Only keyboard focus gets `hover`.
- The selected name stays weight 400. Brief 4 asks for 600.
- The held count reads "2 held" without the pause mark from brief 4.

Zeron's session row is the cleaner model: name on the left, one corner slot on the right that shows either the status word or the age, never both, 2 pt between rows, height 29 for one line and 45 when a second line shows.

## 2. Targets

| Rule | Value | Source |
|---|---|---|
| Row height, one line (default) | 29 pt, content vertically centered | Zeron `sidebar_row_height` compact |
| Row height, two lines | 45 pt: name line `type_body` 13/18, 2 pt gap, second line `type_meta` 12/16, centered as a block | Zeron `chat_row_height` without metadata |
| Row gap | 2 pt between rows and between a group header and its first row | Zeron `SIDEBAR_LIST_GAP` |
| Group header | same height as a one-line row (29 pt) | keeps the list on one pitch |
| Padding and radius | unchanged: 8 pt inside the row, 4 pt list inset, radius 6 | brief 3.3 |
| Left | 16 pt status slot (wave 2 mark), 6 pt gap, name. Name truncates by brief 4's rules | brief 4 |
| Right slot | one item, right-aligned, never clips: | |
| | 1. Waiting, Failed, Stale or You: the status word, `type_meta` `text_muted` | brief 4, C10, C12 |
| | 2. otherwise, held messages: "⏸ 2 held", `type_meta` `text_muted` | brief 4 |
| | 3. otherwise: the age, `type_meta` `text_faint`, tabular digits | brief 4 |
| Two-line mode, second line | everything the right slot dropped, joined by " · ": held count, "paused", age. `text_muted`, truncates at the end | brief 3.3 second metadata line |
| Fills | rest `surface`, mouse hover `hover`, selected `selected` (hover never changes a selected row), keyboard focus 2 pt `focus` ring. Hover fade 120 ms ease-out (interaction feedback, allowed by brief 3.3), instant with Reduce Motion. Selection changes are instant | brief 3.3, Zeron row hover rule |
| Selected name | weight 600 | brief 4 |
| Rail | rail rows take the same 29 pt height and 2 pt gap, so a seat sits at the same y in rail and roster | one pitch |

Two-line mode needs a setting, and none exists yet (U3-10 adds no density control). Build it behind the same row function with a `two_line: bool` argument, default false, and grade it with a fixture switch. Do not add a settings row for it in this wave.

Everything the right slot drops stays in the tooltip and the accessibility label, which already read "{name}, {primary status}, {secondary}, last active {age}".

Density check against C14 (at least 20 seat rows visible at 1280 x 800): with wave 1's 38 pt title row and divider, the list has 761 pt. At a 31 pt pitch that is 24 entries, so at least 22 seat rows even with two group headers in view. C14 is graded in one-line mode only.

Brief changes: this note replaces the row diagram and the "Age" and "Secondary indicators" bullets in workbench brief 4, and the 28 / 44 row heights in 3.3. The designer updates the brief in the grade PR once the build merges.

## 3. Out of scope

Status mark color (wave 2), chips (wave 3), drag to reorder, group collapse state, and any new data in the row.

## 4. Acceptance

Capture the PR head and its main base with `docs/scripts/ui-capture`: light and dark at 1280 x 800 and 760 x 480, 2 runs with identical hashes. Use `--capture-fixture populated` for layout, add `--seat-count 100` for C14, and use the two-line fixture switch for checks 2 and 6. Every fixture launch requires an existing scratch `--data-dir`. Hover needs one on-screen pass with a lead GO. Measurements are in points at 2x.

| # | Check | Pass when |
|---|---|---|
| 1 | Height and pitch | one-line rows are 29 pt with 2 pt between them, group headers 29 pt, rail rows the same |
| 2 | Two-line | two-line rows are 45 pt, name line and second line centered as a block |
| 3 | One right slot | every row shows exactly one right item, chosen by the order in section 2. Its right edge lines up across all rows within 0.5 pt |
| 4 | Attention words | every Waiting, Failed, Stale and You row shows its word. No Running or Idle row does (C12) |
| 5 | Nothing lost | for 10 sampled rows the tooltip and accessibility label still carry status, held count and age |
| 6 | Second line | in two-line mode the second line carries the dropped items and truncates at the end |
| 7 | Fills | mouse hover shows `hover` on an unselected row and leaves a selected row unchanged. Selected name is weight 600 |
| 8 | Density | at least 20 seat rows visible at 1280 x 800, 100-seat fixture (C14) |
| 9 | No regressions | keyboard navigation, focus ring, truncation and Cmd-\ behave as on main |

## 5. Sources

Read 2026-10-23. Copying MIT or Apache code is allowed with the required legal notices kept once (owner, 07:33, #265). Zed is GPL, so only its numbers may be cited.

- Zeron [c044870](https://github.com/zeronsh/zeron/tree/c04487045e5f934818ab21bf5b7b7fbed16ef3d6) (MIT): `crates/ui/src/shell.rs` `chat_row_height` (45 without metadata), `sidebar_row_height` (29 compact, 45 minus 16 without a label), `SIDEBAR_LIST_GAP` (2), session row (px 8, py 6, gap 2, corner slot shows the status word or the time, hover wash never applied to the selected row).
- Zeron screenshots at the same commit: `docs/screenshots/sidebar-layout/detailed.png`, `compact.png`.
- Hull main 84ed637: `crates/app/src/shell.rs` (`seat_row`, `sidebar_entries`, rail list near line 1608), `crates/app/src/theme.rs` (`SEAT_ROW_HEIGHT`, `GROUP_LABEL_HEIGHT`). Workbench brief 3.3, 4 and C10 to C14.
