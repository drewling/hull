# Polish wave 2: held-back status marks

Owner: design.designer. Date: 2026-10-23. Builder: ui.impl, as one small U3 row. Grade: native, Pass or Fail per row of the table in section 4.

## 1. Problem on main 84ed637

- The roster draws status with font characters (`SeatStatus::glyph` in `fixtures.rs`: ● ◐ ○ × ◌ ■), not the six SVGs the brief requires (workbench brief 3.3 and 3.4). `status_glyph_font_size` patches their sizes one by one (10, 11, 16, 19 px), so the visible ink still differs per state.
- Every mark is drawn at full status color. Running is the normal state, so a roster of mostly Running seats is a column of saturated green dots that competes with the Waiting, Failed, Stale and You rows the brief says must win the eye (brief 1 and 4).
- Zeron solves the same problem by holding back every routine status: `status_dot_color` draws Working at 0.55 alpha and keeps full strength only for the state that needs the user. Hull's attention states are different (Waiting, Failed, Stale, You), but the idea carries over.

## 2. Targets

| Rule | Value | Why |
|---|---|---|
| Mark source | the six SVGs in `docs/design/assets/status/`, copied to `crates/app/assets/status/`, drawn with `svg()` in a fixed 16 x 16 slot. Delete `SeatStatus::glyph` from the render path and `status_glyph_font_size` | brief 3.4. Font characters go |
| Visible ink | 8 px, plus or minus 1, for every state, measured in a native capture | brief 3.3 |
| Running | `status_running` at 0.7 alpha over the row fill | routine state, held back |
| Idle | `text_faint` at full alpha | already neutral gray |
| Waiting, Failed, Stale, You | their status color at full alpha | attention states keep full strength |
| Increase Contrast on | every mark at full alpha | the system setting asks for more contrast, not less |
| Same rule everywhere | roster rows, rail glyphs and the collapsed group dot (brief 4) once it exists. The detail status pill also switches to the SVG mark, but keeps full strength (wave 3 owns the pill) | one vocabulary |

Why 0.7 and not Zeron's 0.55: Hull's light theme must keep state marks at 3:1 (slice 04 PLAN visual criteria, WCAG non-text contrast). Computed with the WCAG formula on main's tokens:

| Running at alpha | light on `surface` / `hover` / `selected` | dark on `surface` / `hover` / `selected` |
|---|---|---|
| 0.55 | 2.46 / 2.39 / 2.33 (fails) | 3.92 / 3.69 / 3.50 |
| 0.7 | 3.31 / 3.17 / 3.04 | 5.61 / 5.11 / 4.77 |
| 1.0 (main) | 6.18 / 5.71 / 5.26 | 10.37 / 8.99 / 8.19 |

Idle at `text_faint` full alpha is 5.75:1 (light) and 6.48:1 (dark) on `surface`. Fading Idle as well would drop it under 3:1 on `selected` in light (2.80 at 0.7), so Idle stays as it is.

Apply the alpha in one place: a `Theme::status_mark_color(status, increase_contrast)` helper next to `status_color`. Rows, rail and the group dot call it. No per-call-site opacity.

## 3. Out of scope

Row height, right slots and status words are wave 4. The detail status pill and any chip are wave 3. No spinner or animation for Running. Status marks never animate. The only motion the brief allows is the text caret plus interaction feedback (hover fades and the palette opening, at most 120 ms ease-out, instant with Reduce Motion, brief 3.3), and a status mark is not interaction feedback.

## 4. Acceptance

Capture the PR head and its main base with `docs/scripts/ui-capture`: light and dark at 1280 x 800 and 760 x 480, 2 runs with identical hashes, explicit `--capture-fixture populated` plus `--seat-count 100` for density. Fixture mode requires an existing scratch `--data-dir`. Measurements are in points at 2x, colors sampled from the capture.

| # | Check | Pass when |
|---|---|---|
| 1 | SVG marks | no font status characters remain in roster, rail or detail pill. `SeatStatus::glyph` has no caller outside tests and accessibility text |
| 2 | Ink size | each of the six marks has 8 px of visible ink, plus or minus 1, centered in its 16 px slot |
| 3 | Running held back | sampled Running ink equals `status_running` at 0.7 over the row fill, within 2 per channel, in both themes |
| 4 | Attention at full | Waiting, Failed, Stale and You ink equals the full token, within 2 per channel |
| 5 | Contrast | every mark is at least 3:1 against `surface`, `hover` and `selected` in both themes |
| 6 | Grayscale | in a grayscale render of the roster, the six states are told apart by shape alone |
| 7 | Increase Contrast | with system Increase Contrast on, Running is full strength. This needs an on-screen pass with a lead GO, because release builds ignore `HULL_INCREASE_CONTRAST`. A debug capture alone is Not graded |
| 8 | No regressions | selection, focus ring, tooltips and accessibility labels unchanged from main |

## 5. Sources

Read 2026-10-23. Copying MIT or Apache code is allowed with the required legal notices kept once (owner, 07:33, #265). Zed is GPL, so only its numbers may be cited.

- Zeron [c044870](https://github.com/zeronsh/zeron/tree/c04487045e5f934818ab21bf5b7b7fbed16ef3d6) (MIT): `crates/ui/src/shell/spaces.rs` `status_dot_color` (Working 0.55, AwaitingInput 0.6, Errored 0.65, Completed 0.9), `crates/ui/src/shell.rs` row status slot (6 px dot, 11 px check, 13 px slot).
- Zeron screenshots at the same commit: `docs/screenshots/sidebar-layout/detailed.png`, `compact.png`.
- [WCAG 2.2 non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html), checked 2026-10-21 (brief).
- Hull main 84ed637: `crates/app/src/fixtures.rs` (`SeatStatus::glyph`), `crates/app/src/shell.rs` (`seat_row`, rail at line 1584, `detail_status_pill`, `status_glyph_font_size`), `crates/app/src/theme.rs`.
