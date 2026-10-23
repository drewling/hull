# Grading plan: 12-seat fixture roster and the sidebar as one component

Owner: design.designer. Date: 2026-10-23. Base: main 943e915. This is how the designer will grade two ui.impl rows natively. It adds no gate. Part A is the 12-seat fixture roster (the Plan row after polish wave 4). Part B is the sidebar rebuilt as one component, from the [sidebar and roster teardown](../../../../../docs/reports/sidebar-roster-teardown-20261023.md). The grades go in [visual-review.md](visual-review.md) with boards under `proof/roster/` and `proof/sidebar/`.

## Rules for both parts

Corrections from the design.architect review of #289 (2026-10-23, folded in at the lead's direction) are built into these rules. Nobody grades against this plan at 276ae51.

- **Evidence comes from release builds only.** Every Pass or Fail in this plan comes from a release `hull-app` built at the exact baseline SHA and the exact candidate SHA, packaged with `scripts/macos/package-app.sh` and signed with `docs/scripts/sign-dev app`. Debug builds and debug-only overrides (`HULL_APPEARANCE`, `HULL_INCREASE_CONTRAST`, read only under `cfg!(debug_assertions)`) are preparation only: PR before and after, layout checks, scenario dry runs. They are never grade, U7b or mission-close evidence.
- **Driving the release app.** `docs/scripts/ui-capture/capture.sh` runs any binary through `HULL_APP_BIN`, so the release binary inside the signed bundle is parked and driven the same way. Its theme comes from the system appearance, not from the capture tool's light or dark argument. Light runs use the owner's light setting. Dark runs set the system to Dark for the run under a lead GO, record the original values first, and restore and read them back after, as in the U3-12 dark grade. Capture fixtures are selected only with explicit `--capture-fixture` and `--seat-count` arguments, and require an existing scratch `--data-dir` outside Application Support/Hull.
- **Frozen baseline.** Each grade names one baseline SHA, fixed when the grade starts and recorded in the grade section, for example the PR's merge base. It is not a moving `origin/main`. Before frames, after frames and the comparison all use that SHA and the candidate SHA.
- **Carrying a grade to a new head.** A grade carries to a new candidate SHA only if nothing that affects rendering changed between the two: `crates/`, `assets/`, every `Cargo.toml`, `Cargo.lock`, `rust-toolchain*`, `scripts/macos/` packaging, theme and fixture code, and the capture inputs (`docs/scripts/ui-capture/` and the grade-kit scenarios). Checked with `git diff --stat` over those paths, recorded in the grade. Anything else means a new release build and a new grade.
- Light and dark at 1280 x 800 and 760 x 480. 2 runs per config with identical hashes. A run where a key should change the screen and the frames match is dropped keys, so it is discarded and rerun.
- Every check is Pass, Fail or Not graded. Anything read only from code is Not graded here. Code-only points go to the reviewer.
- **Not graded never waives required behavior.** A check for behavior the SPEC or a brief requires is Pass or Fail. If it cannot be shown, it is a Fail with the blocker named, or the lead defers it by name to a later row outside this PR. A deferred check is not part of this grade's Pass and never counts toward U7b or mission acceptance. Not graded is only for things this plan does not require: code structure (reviewer), and behavior no SPEC or brief requires.
- Measurements are in points at 2x. Grayscale checks convert the capture with `sips -m` to Generic Gray.
- Waves 1 to 4 land first, so their targets are the baseline here. A check that waves 1 to 4 already own is graded as "no regression", not again from scratch.

## Part A: 12-seat fixture roster

Target: [workbench brief 10, item 3](../../../../../docs/design/slice-04-workbench.md#10-hand-off-to-uiimpl). Use `--capture-fixture populated` or `--capture-fixture disconnected` for the 12 seats in the brief's table. Add `--seat-count N` for a generated stress roster. Every fixture capture also passes `--data-dir <existing-scratch-dir>` outside Application Support/Hull.

### Scenarios

The current scenarios press Down a set number of times, so they land on different seats once the order changes. The grade uses these new scenarios. ui.impl may add them to `docs/scripts/ui-capture/` in the same PR, or the designer keeps them in the grade kit.

| Scenario | Steps | Lands on |
|---|---|---|
| `roster12.scn` | shot at launch, then Down x4 and shot, Return and shot | row 4 `designer` Waiting, then its detail |
| `roster12-held.scn` | Down x5, Return, shot | row 5 `impl` (core), Running with 2 held |
| `roster12-twin.scn` | Cmd-K, type `impl`, shot, Esc | both `impl` rows in the palette |
| `roster12-long.scn` | Down x10, Return, shot | row 10 `provider-smoke-20261021-a3f9`, Stale. Replaces the designer's grade-kit `stale.scn` (not in `docs/scripts/ui-capture/` on main), which opens `seat-010` |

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
| A10 | Disconnected | `--capture-fixture disconnected` marks all 12 Stale, with the banner from U3-6 and U3-7 | all four |
| A11 | No project | `--capture-fixture no-project` lists Hull, OpenRig and jcode | wide light and dark |
| A12 | Stress roster unchanged | `--capture-fixture populated --seat-count 100` frames match the frozen baseline's 100-seat default pixel for pixel. C14 is still graded there (at least 20 seat rows visible) | wide light and dark |
| A13 | Capture default | the PR body's before and after use the 12-seat roster (UI merge gate, item 1) | PR body |

Seat ID stability (`seat-lead`, `seat-impl-core`, `seat-impl-ui`) is required by brief 10 but has no screen. It is proved by a unit test in the PR that the reviewer checks, and is listed in the grade as "test evidence, reviewer", not as a native Pass.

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
- Resize (200 to 360 pt, saved per window) and group collapse with the attention dot are required by brief 2 and 4 and are not on main today. They are not optional. If this PR builds them, B9 and B10 grade them Pass or Fail. If it does not, the lead names the later row that will, and B9 and B10 are recorded as deferred to that row. Either way they are never Not graded and never counted as passed here.

### Checks

| # | Check | Pass when | How |
|---|---|---|---|
| B1 | No visual change at rest | every frame of `workbench.scn`, `tab.scn`, `row-enter.scn`, `focus.scn`, `rail-focus.scn`, `rail-row-enter.scn` and `palette-pick-overlay.scn` matches the frozen baseline pixel for pixel, in all four configs. Any difference is listed and must be one the PR states as intended | parked, head vs base |
| B2 | Widths | sidebar right border at 248 pt, rail border at 48 pt | parked, wide and rail |
| B3 | Wide hide releases width | after Cmd-\ at 1280 x 800, the detail starts at the window's left edge with wave 1's 88 pt title inset, and no sidebar pixels remain. Cmd-\ again restores 248 pt and the selected row | `focus.scn`, wide light and dark |
| B4 | Rail and overlay | at 760 x 480 the rail shows, Cmd-\ opens the overlay with the ring on the selected row, Esc closes it and the ring returns to the rail mark (C4 rail path) | `rail-focus.scn`, rail light and dark |
| B5 | Crossing 960 pt | resizing from 1280 to 760 and back switches expanded to rail and back, keeps the selection, and leaves no overlay open | on-screen, lead GO, window resized with Accessibility |
| B6 | Same pitch | a seat sits at the same y in roster and rail (wave 4, one pitch), within 0.5 pt | parked, wide vs rail |
| B7 | Collapse motion | the toggle settles within 120 ms, or is instant. With Reduce Motion on, instant (brief 3.3, C9, required) | on-screen screen recording at 60 fps, lead GO. Reduce Motion is a system setting: it is turned on for the run under the same GO and restored after. If that GO is not given, B7 is a Fail with the blocker named, or deferred by name, never Not graded |
| B8 | Focus | Tab order, focus-visible ring (U3-8), palette pick ring (U3-1) and Cmd-1/2 behave as at the frozen baseline | covered by B1 frames |
| B9 | Resize | dragging the edge stops at 200 and 360 pt, the width survives a relaunch, and hide then show returns to the dragged width | on-screen, lead GO. Required by brief 2: Pass or Fail if built, otherwise deferred by name |
| B10 | Group collapse | a collapsed group shows its chevron closed and an amber or red dot when a seat inside needs attention. Down skips its hidden rows | parked with a scenario, or on-screen if only the pointer can collapse. Required by brief 4: Pass or Fail if built, otherwise deferred by name |
| B11 | Tokens in one place | code structure, judged by the reviewer, not by a screen. Not graded natively | reviewer |

B1 is the main check. If the rebuild is meant to look the same, matching the frozen baseline pixel for pixel is stronger evidence than any measurement. If waves 1 to 4 merge first, the frozen baseline is a SHA that includes them.

## What this plan cannot prove natively

These are required behaviors whose proof needs a system setting or a real pointer. Each is graded on-screen under a lead GO, with settings restored after. Without the GO each is a Fail with the blocker named, or deferred by name by the lead. None is Not graded.

- Hover fills (wave 4 check 7).
- Live appearance switching (C7).
- Increase Contrast on the release app (C8), which reads only the system setting.

Code structure, such as one component or one width token, is the reviewer's to judge. A screen only shows that nothing changed.
