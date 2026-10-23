# Grading plan: 12-seat fixture roster and the sidebar as one component

Owner: design.designer. Date: 2026-10-23. Base: main 943e915. This is how the designer will grade two ui.impl rows natively. It adds no gate. Part A is the 12-seat fixture roster (the Plan row after polish wave 4). Part B is the sidebar rebuilt as one component, from the [sidebar and roster teardown](../../../../../docs/reports/sidebar-roster-teardown-20261023.md). The grades go in [visual-review.md](visual-review.md) with boards under `proof/roster/` and `proof/sidebar/`.

## Rules for both parts

- Build the exact PR head, and its `origin/main` base for before frames. Debug build for parked captures with [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md). On-screen checks (hover, drag, resize, fullscreen) need a lead GO and use the signed release build.
- Light and dark at 1280 x 800 and 760 x 480. 2 runs per config with identical hashes. A run where a key should change the screen and the frames match is dropped keys, so it is discarded and rerun.
- Every check is Pass, Fail or Not graded. Anything read only from code is Not graded here. Code-only points go to the reviewer.
- A grade covers the exact tree captured. If the head moves, the grade moves with it only when `crates/app` is unchanged.
- Measurements are in points at 2x. Grayscale checks convert the capture with `sips -m` to Generic Gray.
- Waves 1 to 4 land first, so their targets are the baseline here. A check that waves 1 to 4 already own is graded as "no regression", not again from scratch.

## Part A: 12-seat fixture roster

Target: [workbench brief 10, item 3](../../../../../docs/design/slice-04-workbench.md#10-hand-off-to-uiimpl). With no variable set, the populated and disconnected screens show the 12 seats in the brief's table. `HULL_FIXTURE_SEAT_COUNT=N` keeps the generated stress roster.

### Scenarios

The current scenarios press Down a set number of times, so they land on different seats once the order changes. The grade uses these new scenarios. ui.impl may add them to `docs/scripts/ui-capture/` in the same PR, or the designer keeps them in the grade kit.

| Scenario | Steps | Lands on |
|---|---|---|
| `roster12.scn` | shot at launch, then Down x4 and shot, Return and shot | row 4 `designer` Waiting, then its detail |
| `roster12-held.scn` | Down x5, Return, shot | row 5 `impl` (core), Running with 2 held |
| `roster12-twin.scn` | Cmd-K, type `impl`, shot, Esc | both `impl` rows in the palette |
| `roster12-long.scn` | Down x10, Return, shot | row 10 `provider-smoke-20261021-a3f9`, Stale. Replaces `stale.scn`, which opens `seat-010` |

If the first Down focuses row 1 rather than row 2, the counts shift by one. The first run's ring frame settles it, and the scenario is fixed before run 2.

### Checks

| # | Check | Pass when | Config |
|---|---|---|---|
| A1 | Order and groups | 6 group headers in the order main, design, core, ui, review, Ungrouped, with counts 1, 3, 3, 1, 1, 3. The 12 rows match the brief's table in name, pod and order | all four |
| A2 | Every primary status | the roster shows Running, Idle, Waiting, Failed, You and Stale. Each status mark matches wave 2 | wide light and dark |
| A3 | Attention words | `designer` Waiting, `impl-2` Failed, `impl` (ui) You and `provider-smoke-...` Stale show their word. The 8 Running and Idle rows show none (C12) | wide light and dark |
| A4 | Held count | `impl` (core) is the only row with a held count, shown as "⏸ 2 held" in its right slot (wave 4 order) | wide light and dark |
| A5 | Ages | the 7 rows whose right slot is the age (wave 4 order: no attention word, no held count) show the table's age, including "2d" on `docs-writer`. Tabular digits, right edges aligned within 0.5 pt. The other 5 rows carry their age in the tooltip and accessibility label | wide light and dark |
| A6 | Same name, two pods | both `impl` rows are present, in core and ui. The palette lists both, and their context shows the pod, so they can be told apart | `roster12-twin.scn`, wide light |
| A7 | Long name | `provider-smoke-20261021-a3f9` truncates in the middle, keeps `a3f9` visible, and the Stale word in its right slot does not clip. The detail header shows the full name | `roster12-long.scn`, all four |
| A8 | Grayscale | in a grayscale capture every status is told apart by its mark alone (C10) | wide light and dark |
| A9 | Fits without scrolling | at 1280 x 800 all 18 entries are visible with no scroll. At 760 x 480 every rail mark is visible or reached by Down, and the ring stays in view | all four |
| A10 | Disconnected | `HULL_FIXTURE_STATE=disconnected` marks all 12 Stale, with the banner from U3-6 and U3-7 | all four |
| A11 | No project | `HULL_FIXTURE_STATE=no-project` lists Hull, OpenRig and jcode | wide light and dark |
| A12 | Stress roster unchanged | `HULL_FIXTURE_SEAT_COUNT=100` frames match main's 100-seat default pixel for pixel. C14 is still graded there (at least 20 seat rows visible) | wide light and dark |
| A13 | Capture default | the PR body's before and after use the 12-seat roster (UI merge gate, item 1) | PR body |

Seat ID stability (`seat-lead`, `seat-impl-core`, `seat-impl-ui`) is test evidence, not a screen. It is Not graded natively and is left to the reviewer.

After the merge the designer updates the [U7b plan](u7b-plan.md) row numbers and scenario names to the 12-seat order, in the grade PR.

## Part B: sidebar as one component

Target: one sidebar component that owns the expanded roster, the 48 pt rail and the hidden state, with one width token and layout code that reads row sizes from the theme. Teardown sections 1 and 3. Most of this is structure, which a screen cannot see. So the native grade has two jobs: prove the rebuild changes nothing it should not change, and grade the few behaviors that are new.

### Decisions the grade assumes

These come from the brief and the teardown. If the PR takes a different line, ui.impl or the lead says so in the PR, and the plan follows.

- Width stays 248 pt (brief 2), not gpui-component's 255. The rail stays 48 pt.
- Wide hide is the offcanvas mode. It releases its layout width, so the main region fills the window (brief 2, U3-5). It is not an overlay and not a slide that leaves space behind.
- Narrow below 960 pt is the icon mode (rail), and Cmd-\ there opens the overlay, as today.
- Motion: gpui-component animates collapse over 200 ms. Hull's limit is 120 ms ease-out for interaction feedback, and instant with Reduce Motion (brief 3.3, wave 2). A collapse that is instant is fine. One longer than 120 ms is a Fail.
- Section drag (teardown 2) is not in this row. The roster has no drop targets in slice 04.
- Resize (200 to 360 pt, saved per window) and group collapse with the attention dot (brief 2 and 4) are not on main today. Each is graded only if the PR builds it, and is otherwise listed as not built, not as a Pass.

### Checks

| # | Check | Pass when | How |
|---|---|---|---|
| B1 | No visual change at rest | every frame of `workbench.scn`, `tab.scn`, `row-enter.scn`, `focus.scn`, `rail-focus.scn`, `rail-row-enter.scn` and `palette-pick-overlay.scn` matches main pixel for pixel, in all four configs. Any difference is listed and must be one the PR states as intended | parked, head vs base |
| B2 | Widths | sidebar right border at 248 pt, rail border at 48 pt | parked, wide and rail |
| B3 | Wide hide releases width | after Cmd-\ at 1280 x 800, the detail starts at the window's left edge with wave 1's 88 pt title inset, and no sidebar pixels remain. Cmd-\ again restores 248 pt and the selected row | `focus.scn`, wide light and dark |
| B4 | Rail and overlay | at 760 x 480 the rail shows, Cmd-\ opens the overlay with the ring on the selected row, Esc closes it and the ring returns to the rail mark (C4 rail path) | `rail-focus.scn`, rail light and dark |
| B5 | Crossing 960 pt | resizing from 1280 to 760 and back switches expanded to rail and back, keeps the selection, and leaves no overlay open | on-screen, lead GO, window resized with Accessibility |
| B6 | Same pitch | a seat sits at the same y in roster and rail (wave 4, one pitch), within 0.5 pt | parked, wide vs rail |
| B7 | Collapse motion | the toggle settles within 120 ms, or is instant. With Reduce Motion on, instant | on-screen screen recording at 60 fps, lead GO. Reduce Motion needs the system setting, so it is changed and restored under the same GO, or Not graded |
| B8 | Focus | Tab order, focus-visible ring (U3-8), palette pick ring (U3-1) and Cmd-1/2 behave as on main | covered by B1 frames |
| B9 | Resize, if built | dragging the edge stops at 200 and 360 pt, the width survives a relaunch, and hide then show returns to the dragged width | on-screen, lead GO |
| B10 | Group collapse, if built | a collapsed group shows its chevron closed and an amber or red dot when a seat inside needs attention. Down skips its hidden rows | parked with a scenario, or on-screen if only the pointer can collapse |
| B11 | Tokens in one place | Not graded natively. The reviewer checks that widths, row height and indent come from the theme | reviewer |

B1 is the main check. If the rebuild is meant to look the same, matching main pixel for pixel is stronger evidence than any measurement. If waves 1 to 4 merge first, the base is the main that includes them.

## What this plan cannot prove

- Hover fills need a real pointer. They are graded only in an on-screen pass with a lead GO (wave 4 check 7).
- Live appearance switching (C7) and Increase Contrast in release builds need system settings. Both stay with the mission-close checklist rows.
- Code structure, such as one component or one width token, is the reviewer's to judge. A screen only shows that nothing changed.
