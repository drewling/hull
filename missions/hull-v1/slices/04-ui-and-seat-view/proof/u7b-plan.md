# Slice 04 U7b visual review plan (designer prep)

Owner: design.designer. Prepared 2026-10-22. U7b grades the release `hull-app` at the accepted SHA against [workbench section 8](../../../../../docs/design/slice-04-workbench.md#8-visual-acceptance-checklist) (C1 to C14) and [palette section 11](../../../../../docs/design/slice-04-palette.md#11-visual-acceptance-checklist-u3) (C15 to C30). This file is the plan and the empty index. The grade itself goes in [visual-review.md](visual-review.md) as a "U7b at {sha}" section, and core.qa links it from `proof/index.md`.

## Rules

- Release build at the exact accepted SHA, captured with [`docs/scripts/ui-capture`](../../../../../docs/scripts/ui-capture/README.md). Light and dark at 1280 x 800, plus light and dark at 760 x 480 (the minimum size, C6).
- Default realistic 12-seat fixture unless the row says otherwise. Stress roster only for C14 (`HULL_FIXTURE_SEAT_COUNT=100`) and the palette cap (`=1000`).
- Every row is Pass, Fail or Not graded. A row read from code is Not graded. Each scenario needs 2 valid runs, and every run is hash-checked: frames that should differ must differ.
- No captures while the screen is locked or the owner is in a full-screen Space (capture exits 3 or 5). Those runs are discarded and logged, not graded.
- Behavior that a still cannot prove (Enter, Escape, focus return, live appearance switch, follow latest) is graded from a frame sequence, with the key sequence stated.
- Each finding names the brief rule, the frame, and a fix item for ui.impl. Fixes are ui.impl PRs. A finding closes only on a native re-grade.

## Screen and state index

Status values: Ready (main can reach the state today. Rows that name a fixture seat by row number need the 12-seat fixture from ui.impl's fixture PR), Waiting on {item} (needs code that has not landed), or Not in v1 scope. "Scenario" is the `.scn` file or env that reaches the state.

### Shell

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Populated, grouped and Ungrouped, no seat selected | default | C1 to C3, C5, C10, C12, C13 | Mobbin Relevance AI agent queues, Lemni agents (workbench 9) | Ready |
| Seat selected, focus ring keyboard path | `tab.scn`, `row-enter.scn` | C4 | Zed/Zeron sidebar focus | Ready |
| 100-seat density | `HULL_FIXTURE_SEAT_COUNT=100` | C14 | Zeron `sidebar-layout_compact.png` | Ready |
| Long name truncation, full value in tooltip | row 10 `provider-smoke-20261021-a3f9` | C5 | none | Ready (tooltip needs a real pointer, Not graded by the capture tool) |
| Held count | row 5 `impl` "⏸ 2 held" | C12 | none | Ready |
| Rail at 760 x 480, overlay open and closed | `rail-focus.scn` | C6, C4 | Zed narrow dock | Ready |
| Wide Toggle sidebar hides | `focus.scn` Cmd-\ | C6 | Zed `workspace::ToggleLeftDock` | Waiting on U3-5 |
| No project | `HULL_FIXTURE_STATE=no-project` | C29, C13 | Zeron `tabs-empty-state.png` | Ready |
| Loading (blank first 150 ms, then skeleton) | `HULL_FIXTURE_STATE=loading` | C9 | none | Ready |
| Project load error | `HULL_FIXTURE_STATE=error` | C1, C13 | none | Ready |
| No seats | `HULL_FIXTURE_STATE=no-seats` | C29 | none | Ready |
| Runtime disconnected banner vs seat Stale | `HULL_FIXTURE_STATE=disconnected` | C29, C10 | none | Ready (U3-2 open) |
| Appearance switches live | the owner's macOS appearance setting. `HULL_APPEARANCE` is fixed at launch, so it cannot prove a live switch | C7 | none | Not graded unless the owner flips it during a session |
| Increase Contrast | needs `HULL_INCREASE_CONTRAST=1` | C8, C30 | none | Waiting on U3-3 |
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
| Header, tabs, control bar, empty transcript | `detail.scn` open | C1 to C4, C13 | Mobbin Browserbase run detail, Lemni agents | Waiting on R10 PR |
| Cmd-1 and Cmd-2 tab switch with detail focus | `detail.scn` | C4 | Zed tab strip | Waiting on R10 PR |
| Missing model and cost | header "model unavailable", "cost unavailable" | C13 | none | Waiting on R10 PR |
| Stale seat header "Last updated {age} ago" | `stale.scn` | C29 | none | Waiting on R10 follow-up |
| Failed, running, idle header pill | open rows 6, 1, 2 | C10 | none | Waiting on R10 PR |
| Active transcript, tool rows, errors, provisional text | needs U4 transcript | C1, C3 | Mobbin Browserbase run detail | Waiting on U4 |
| New output pill, follow latest, gap or reset | needs live output | C9 | none | Waiting on U4 |
| Terminal observe, ended, unavailable | needs PTY | C1, C2 | Mobbin Bolt.new terminal | Waiting on U6a |

### Control (5.4)

| State | How to reach | Checklist rows | Reference | Status |
| --- | --- | --- | --- | --- |
| Observing | R10 control bar | C13 | Mobbin Devin take control | Waiting on R10 PR |
| Pause requested, paused, taking control, blocked, lease lost, handing back | needs U5 control facade | C10, C13 | Mobbin Devin take control | Waiting on U5 |
| You (violet frame) | needs U5 | C11 (25% thumbnail) | Mobbin Devin take control | Waiting on U5 |
| Held review sheet | needs U5 | C4, C21 | none | Waiting on U5 |

## Boards

One board per screen family, built with [`docs/scripts/ui-capture/board.sh`](../../../../../docs/scripts/ui-capture/board.sh) (one row per run, frames labeled). Each family gets two boards, one from the prior accepted SHA (before) and one from the U7b SHA, each with its 2 runs as rows. The grade places them one above the other and cites the reference by URL beside them (Mobbin images are not redistributed). Boards go in `proof/u7b/`.

## Open before U7b can start

- U3-1 to U3-5 in [visual-review.md](visual-review.md#u3-open-items-for-uiimpl-2026-10-22).
- R10, G4, Lucide and 12-seat fixture PRs merged and graded.
- U4, U5, U6a land the transcript, control and terminal states. Rows waiting on them stay Not graded until then and are not dropped from the index.
