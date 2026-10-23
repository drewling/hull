# Polish wave 3: one chip

Owner: design.designer. Date: 2026-10-23. Builder: ui.impl, as one small U3 row. Grade: native, Pass or Fail per row of the table in section 4.

## 1. Problem on main 84ed637

Hull has one chip-like shape today, the detail status pill (`detail_status_pill`): 24 pt high, 8 pt side padding, radius 6, `surface` fill, font glyph plus label in the full status color. On the detail header's `bg` the `surface` fill is nearly invisible, so it reads as colored text floating next to the title, not as a chip.

Keycaps are a separate element with their own spec (workbench brief 7.1: radius 4, 1 px `border`, padding 1/5) and are not chips. This wave does not touch them.

Slices 05 to 08 will add more chips (work state, routine state, voice state). Without one shape now, each will invent its own.

Zeron uses one filled badge everywhere (`settings/widgets.rs` `badge`): filled wash, no outline, 8 pt side padding, 2 pt vertical padding, full radius, muted text. Its status variant (`badge_active`) is the same shape with the status color at 12 percent as fill and the status color as text. gpui-component 0.8.0 `Tag` has the same idea (variants, outline option, rounded option), but its small size uses 10 px text, which is under Hull's 11 px floor.

## 2. Target: `tag()`

| Property | Value |
|---|---|
| Height | 20 pt |
| Padding | 8 pt left and right, 0 vertical (height is fixed) |
| Radius | 6 pt, the brief's control radius. No new radius |
| Type | `type_meta`, 12 / 16, weight 400 |
| Border | none |
| Neutral tone | text `text_muted`, fill `text_muted` at 12 percent over the parent |
| Status tone | text in the status color, fill the same color at 12 percent over the parent. Optional leading 16 pt status mark (wave 2 SVG) with a 4 pt gap |
| Interaction | a tag is a label, not a button, and has no hover or focus of its own. The one exception is the detail status tag once it opens the State popover (brief 5.2): then the whole tag takes the standard focus ring and the `hover` fill on hover, like any control |

One function, `tag(label, tone, theme)`, in the module that holds the other shared controls. About 30 lines. If T2 has moved Hull to gpui-kit by the time this is built, wrapping gpui-component's `Tag` with a custom variant is fine only if the result hits every number above.

Contrast of tag text on its own fill (WCAG formula, main's tokens, 12 percent tint):

| Tone | light on `bg` | light on `surface` | dark on `bg` | dark on `surface` |
|---|---|---|---|---|
| neutral | 6.43 | 5.92 | 6.28 | 5.81 |
| Running | 5.66 | 5.17 | 8.89 | 8.22 |
| Waiting | 5.60 | 5.11 | 9.22 | 8.52 |
| Failed | 5.40 | 4.92 | 5.95 | 5.53 |
| You | 5.08 | 4.64 | 7.63 | 7.05 |

All are at least 4.5:1. Do not put a status tag on `selected`: light You drops to 3.99 there.

## 3. Where it goes

| Place | Change |
|---|---|
| Detail header status pill | becomes `tag` with the status tone and the wave 2 mark. Full color: the detail view shows one seat, so wave 2's hold-back does not apply |
| Keycaps | unchanged, brief 7.1 |
| Roster rows | no tags. Rows carry words in the right slot (wave 4), never chips |
| Slices 05 to 08 | any new chip uses `tag`. A second chip style is a Fail on checklist item 5 at mission close |

## 4. Acceptance

Capture the PR head and its main base with `docs/scripts/ui-capture`: light and dark at 1280 x 800 and 760 x 480, 2 runs with identical hashes, with the default fixture states Running, Waiting, Failed, Stale and You selected in turn (`states.scn`). Measurements are in points at 2x.

| # | Check | Pass when |
|---|---|---|
| 1 | Size | the status tag is 20 pt high, 8 pt from its edge to the mark or text, radius 6 |
| 2 | Fill | sampled fill equals the tone color at 12 percent over the header, within 2 per channel |
| 3 | Text | tag text is 12 pt, the tone color, and at least 4.5:1 on its fill in both themes |
| 4 | One shape | no other filled or rounded text label remains in the app except buttons, keycaps and the palette field |
| 5 | Keycaps untouched | palette and footer keycaps match main pixel for pixel |
| 6 | Header fit | at 760 x 480 the tag, cost and Control never clip or overlap the title. The title truncates first |
| 7 | No regressions | detail header order, focus ring and palette behavior as on main |

## 5. Sources

Read 2026-10-23. Copying MIT or Apache code is allowed with the required legal notices kept once (owner, 07:33, #265). Zed is GPL, so only its numbers may be cited.

- Zeron [c044870](https://github.com/zeronsh/zeron/tree/c04487045e5f934818ab21bf5b7b7fbed16ef3d6) (MIT): `crates/ui/src/settings/widgets.rs` `badge` and `badge_active` (px 8, py 2, full radius, 10.5 text, wash 0.08 or status 0.12).
- gpui-component 0.8.0 (Apache-2.0), [longbridge/gpui-component](https://github.com/longbridge/gpui-component): `src/tag.rs` (`TagVariant`, outline and rounded options, small size 10 px text with px 6 and py 2, medium 12 px text with px 10 and py 4).
- Hull main 84ed637: `crates/app/src/shell.rs` (`detail_status_pill`, `disabled_detail_action`). Workbench brief 5.1 and 7.1.
