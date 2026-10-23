# Mission close: side-by-side screenshot checklist

Owner: design.designer. Date: 2026-10-23. This is the capture list for the [mission close criterion](../../missions/hull-v1/SPEC.md#mission-close-criterion-final-native-visual-grade). It adds no gate. The designer grades last, on the release Hull app, each surface Pass or Fail.

## Rules for every pair

- Hull: the exact candidate SHA, release build, packaged and signed with `scripts/macos/package-app.sh` and `docs/scripts/sign-dev app`. Captured by window id with `screencapture -l`, 2 runs with identical hashes.
- Four configs per Hull surface: light and dark at 1280 x 800 (wide) and 760 x 480 (rail).
- References: Zed (record the version) for general chrome. Zeron (record the version, or the commit for its fixture screenshots) for agent surfaces. Zeron's own fixture screenshots stand in where the live app only shows its empty state. Zeron paths below are relative to `docs/screenshots/` at [c044870](https://github.com/zeronsh/zeron/tree/c04487045e5f934818ab21bf5b7b7fbed16ef3d6/docs/screenshots).
- Look only in Zed and Zeron. No sign-in, no prompts, no actions. Crop out session names, paths and prompts before committing anything.
- Each pair records: Hull SHA, reference and version, theme, size, Hull image, reference image, findings, Pass or Fail, and the fix PR if it failed.

## Surfaces

| # | Surface | Hull state | Reference | Wide | Rail |
|---|---|---|---|---|---|
| 1 | Title row and window chrome | populated, sidebar shown and hidden | Zed default window, Zeron `sidebar-layout/detailed.png` | yes | yes |
| 2 | Roster | populated, mixed statuses, long names, a selected row | Zeron `sidebar-layout/detailed.png` and `compact.png` | yes | rail glyphs |
| 3 | Seat view, transcript | Working seat | Zeron `appshots/appshots-transcript-dark-1100.png` | yes | yes |
| 4 | Seat view, terminal | same seat, Terminal tab | Zed terminal panel | yes | yes |
| 5 | Control states | Agent, You, Waiting, Stale, Error | Zeron session states, `context-usage/` | yes | yes |
| 6 | Command palette | open, typed query, no results | Zeron `command-palette/light.png`, `light-search.png`, `tabs-commands-no-results.png`. Zed Cmd-Shift-P | yes | yes |
| 7 | Settings | each pane | Zeron `appshots/appshots-settings-*-1100.png`, Zed settings | yes | yes |
| 8 | Banners | runtime disconnected, seat stale | Zed offline or error banner | yes | yes |
| 9 | Overlay | narrow sidebar overlay | Zeron sidebar at narrow width | n/a | yes |
| 10 | Empty, loading, no project | each | Zeron `projectless/` | yes | yes |
| 11 | Focus ring | Tab path through each pane | Zed keyboard focus | yes | yes |
| 12 | Increase Contrast | macOS Increase Contrast turned on in System Settings, light and dark. Release builds ignore `HULL_INCREASE_CONTRAST` and `HULL_APPEARANCE` (both read only under `cfg!(debug_assertions)`), so this row needs an on-screen pass with a lead GO and the setting restored afterwards | system controls with Increase Contrast on | yes | no |
| 13 | About and Dock | About window, Dock icon | macOS standard About panel, Zed About | About only | n/a |
| 14 | Work, inbox, routines (slices 05 and 06) | each list and detail present at mission end | Zeron `todo-panel/` and sidebar sections | yes | yes |
| 15 | User model (slice 06) | each surface present | Zed settings density | yes | yes |
| 16 | Autonomy (slice 07) | each surface present | Zeron session and subagent views | yes | yes |
| 17 | Voice (slice 08) | idle, recording, transcribing | Zeron `appshots/appshots-settings-recording.png` | yes | yes |

Rows 14 to 17 cover only what exists at mission end. Not graded is allowed only for a surface that genuinely does not exist at mission end or that the SPEC puts out of scope, and the lead records the reason in the proof. It never waives a surface the SPEC requires. A required surface that cannot be captured is a Fail with the blocker named, not Not graded.

Theme on the release app follows the macOS appearance setting, because `HULL_APPEARANCE` is read only in debug builds. Dark captures of the release app therefore need the system set to Dark for the run (lead GO, restored afterwards). Debug-build captures through `docs/scripts/ui-capture` are preparation only (PR before and after, layout checks). They are never U7b or mission-close evidence, which must come from the release app built at the exact accepted or candidate SHA.

## Fixed comparisons per pair

Each surface is graded against these checks, as well as by eye:

1. One title row height and one divider line, shared by every pane.
2. Type scale from the workbench brief. No more than three sizes visible in one pane.
3. Spacing on the 4, 8, 12, 16 ladder.
4. One status vocabulary: one shape per state, held-back color, readable in light.
5. One chip style per row.
6. Long names truncate with the full value reachable.
7. Text contrast 4.5:1 and state or focus indicators 3:1, in both themes.
8. Keyboard focus visible only after keyboard use.

The numbers behind checks 1, 4, 5 and the roster pitch are in the polish wave notes: [wave 1 title row](polish-wave1-titlebar.md), [wave 2 status marks](polish-wave2-status.md), [wave 3 one chip](polish-wave3-chip.md), [wave 4 roster rows](polish-wave4-roster.md).

## Output

One section in `missions/hull-v1/slices/04-ui-and-seat-view/proof/visual-review.md` (or the mission proof folder if the lead prefers), with paired boards under `proof/mission-close/`. Final verdict: Pass or Fail, with the list of failed rows and their fix PRs.
