# Slice 04 U7b visual review plan (designer prep)

Owner: design.designer. Prepared 2026-10-22, index refreshed against main 7d41edd (`crates/app` tree ec0e310) at 22:25Z. U7b grades the release `hull-app` at the accepted SHA against [workbench section 8](../../../../../docs/design/slice-04-workbench.md#8-visual-acceptance-checklist) (C1 to C14) and [palette section 11](../../../../../docs/design/slice-04-palette.md#11-visual-acceptance-checklist-u3) (C15 to C30). This file is the plan and the empty index. The grade itself goes in [visual-review.md](visual-review.md) as a "U7b at {sha}" section, and core.qa links it from `proof/index.md`.

## Rules

- Release build at the exact accepted SHA, captured with [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md). Light and dark at 1280 x 800, plus light and dark at 760 x 480 (the minimum size, C6).
- Default realistic 12-seat fixture unless the row says otherwise. Main still defaults to 100 seats (`fixture_seat_count`), so the default rows wait on ui.impl's 12-seat fixture PR. Row numbers below are the current fixture order: 1 `impl` Running with 2 held, 2 `qa` Waiting, 3 `provider-agent-20261021-very-long-name` Idle, 4 `seat-003` Failed, 5 `seat-004` Stale, 6 `seat-005` Human. Stress roster only for C14 (`HULL_FIXTURE_SEAT_COUNT=100`) and the palette cap (`=1000`).
- Every row is Pass, Fail or Not graded. A row read from code is Not graded. Each scenario needs 2 valid runs, and every run is hash-checked: frames that should differ must differ.
- No captures while the screen is locked or the owner is in a full-screen Space (capture exits 3 or 5). Those runs are discarded and logged, not graded.
- Behavior that a still cannot prove (Enter, Escape, focus return, live appearance switch, follow latest) is graded from a frame sequence, with the key sequence stated.
- Each finding names the brief rule, the frame, and a fix item for ui.impl. Fixes are ui.impl PRs. A finding closes only on a native re-grade.

## Screen and state index

Status values: Ready (main 7d41edd can reach the state today, on the 100-seat default until the 12-seat fixture lands), Waiting on {item} (needs code that has not landed), or Not in v1 scope. "Scenario" is the `.scn` file or env that reaches the state.

### Shell

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Populated, grouped and Ungrouped, no seat selected | default | C1 to C3, C5, C10, C12, C13 | Mobbin Relevance AI agent queues, Lemni agents (workbench 9) | Ready |
| Seat selected, focus ring keyboard path | `tab.scn`, `row-enter.scn` | C4 | Zed/Zeron sidebar focus | Ready |
| 100-seat density | `HULL_FIXTURE_SEAT_COUNT=100` | C14 | Zeron `sidebar-layout_compact.png` | Ready |
| Long name truncation, full value in tooltip | row 3 `provider-agent-20261021-very-long-name` | C5 | none | Ready (tooltip needs a real pointer, Not graded by the capture tool) |
| Held count | row 1 `impl` "2 held", and `seat-013` "Waiting 2 held" | C12 | none | Ready (seen in the baseline frames) |
| Rail at 760 x 480, overlay open and closed | `rail-focus.scn` | C6, C4 | Zed narrow dock | Ready |
| Wide Toggle sidebar hides | `focus.scn` Cmd-\ | C6 | Zed `workspace::ToggleLeftDock` | Waiting on U3-5 |
| Banner clear of traffic lights at 760 x 480 | `HULL_FIXTURE_STATE=disconnected`, `c29-sidebar.scn` | C6, C29 | none | Waiting on U3-7 |
| No project | `HULL_FIXTURE_STATE=no-project` | C29, C13 | Zeron `tabs-empty-state.png` | Ready |
| Loading (blank first 150 ms, then skeleton) | `HULL_FIXTURE_STATE=loading` | C9 | none | Ready |
| Project load error | `HULL_FIXTURE_STATE=error` | C1, C13 | none | Ready |
| No seats | `HULL_FIXTURE_STATE=no-seats` | C29 | none | Ready |
| Runtime disconnected banner vs seat Stale | `HULL_FIXTURE_STATE=disconnected`, `c29.scn`, `c29-sidebar.scn` | C29, C10 | none | Ready (U3-2 and U3-6 closed, U3-7 open) |
| Appearance switches live | the owner's macOS appearance setting. `HULL_APPEARANCE` is fixed at launch, so it cannot prove a live switch | C7 | none | Not graded unless the owner flips it during a session |
| Increase Contrast | `HULL_INCREASE_CONTRAST=1`, `contrast.scn` | C8, C30 | none | Ready (U3-3 closed by #211) |
| Reduce Motion | system setting only | C9 | none | Not graded unless a test override lands |

### Palette

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Empty query | `workbench.scn` palette-empty | C15 to C18, C20 | Zeron `tabs-empty-state.png`, `light.png` | Ready |
| Filtered matches with highlight | `palette.scn` "impl" | C17, C19 | Zeron `action-search.png` | Ready |
| Seat rows: glyph, context, age slot | `palette.scn` | C17 | Zeron recent threads | Waiting on U3-4 |
| No results | `workbench.scn` palette-nomatch | C22 | Zeron `tabs-commands-no-results.png` | Ready |
| Unavailable action and reason | `reasons.scn` | C21, C29 | none | Ready |
| Long list and 50-seat cap | `HULL_FIXTURE_SEAT_COUNT=1000` `cap.scn` | C21 | none | Ready |
| Enter, Escape, focus return | `focus.scn`, `palette-pick-overlay.scn` | C23, C26 | none | Ready (U3-1 open) |
| Project scope | switcher click | C28 | none | Not graded (needs a real pointer) |
| IME | needs an input method | C27 | none | Not graded by the tool. Test evidence only |
| Async loading, stale result | needs a runtime | C25 | none | Waiting on U1b and U4 |
| Terminal isolation | needs a terminal | C24 | none | Waiting on U6a |

### Seat detail (R10 static, then U4, U6)

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Header, tabs, control bar, empty transcript | `detail.scn` open | C1 to C4, C13 | Mobbin Browserbase run detail, Lemni agents | Ready (R10 #192 and R10-1) |
| Cmd-1 and Cmd-2 tab switch with detail focus, wide and rail | `detail.scn`, `rail-kbd.scn` | C4, C6 | Zed tab strip | Ready |
| Missing model and cost | header "model unavailable", "cost unavailable" | C13 | none | Ready |
| Stale seat header "Last updated {age} ago" | `stale.scn` (opens row 11 `seat-010`) | C29 | none | Waiting on U3-11 |
| Failed, running, idle header pill | open rows 4, 1, 3 | C10 | none | Ready |
| Active transcript, tool rows, errors, provisional text | needs U4 transcript | C1, C3 | Mobbin Browserbase run detail | Waiting on U4 |
| New output pill, follow latest, gap or reset | needs live output | C9 | none | Waiting on U4 |
| Terminal observe, ended, unavailable | needs PTY | C1, C2 | Mobbin Bolt.new terminal | Waiting on U6a |

### Control (5.4)

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Observing | R10 control bar "Observing · read-only" | C13 | Mobbin Devin take control | Ready |
| Pause requested, paused, taking control, blocked, lease lost, handing back | needs U5 control facade | C10, C13 | Mobbin Devin take control | Waiting on U5 |
| You (violet frame) | needs U5 | C11 (25% thumbnail) | Mobbin Devin take control | Waiting on U5 |
| Held review sheet | needs U5 | C4, C21 | none | Waiting on U5 |

## Baseline

A before set on main 7d41edd is captured with the ee50109 debug binary, which has the same `crates/app` tree (ec0e310): populated (workbench, focus, tab, reasons, detail, stale, rail-kbd), 1000-seat cap, Increase Contrast, and the no-project, loading, error, no-seats and disconnected states. It is a reference for regressions found during prep. It is not a grade and it is not the U7b before row. U7b before and after boards both come from release builds: the before at the exact prior accepted SHA and the after at the exact U7b candidate SHA, as set out in Boards below. Every scenario in every config has two runs with identical frame hashes. Two runs were discarded and recaptured (dark 1280 `detail`, where the window went active and the frames changed, and light 760 `c29`, captured at 1524 px instead of 1520). Frames stay in the designer's scratch kit until a U7b board needs them. The 4 stale-header frames (one per config) are committed as one board, the U3-11 evidence.

## Boards

One board per screen family, built with [`docs/scripts/ui-capture/board.sh`](../../../../../docs/scripts/ui-capture/board.sh) (one row per run, frames labeled). Each family gets two boards, one from the prior accepted SHA (before) and one from the U7b SHA, each with its 2 runs as rows. The grade places them one above the other and cites the reference by URL beside them (Mobbin images are not redistributed). Boards go in `proof/u7b/`.

## Open before U7b can start

- U3-4, U3-5, U3-7, U3-8 and U3-11 in [visual-review.md](visual-review.md#u3-open-items-for-uiimpl-2026-10-22). U3-1, U3-2, U3-3, U3-6 and R10-1 are closed.
- Lucide (with the U3-4 glyph slot) and 12-seat fixture PRs merged and graded. R10, R10-1, C8 and G4 are done.
- U3-11 stale header line.
- The release build at the U7b SHA. Every grade so far used debug builds.
- U4, U5, U6a land the transcript, control and terminal states. Rows waiting on them stay Not graded until then and are not dropped from the index.
