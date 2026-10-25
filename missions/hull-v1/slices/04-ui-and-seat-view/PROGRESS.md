# Progress: UI and seat view

State 2026-10-23: in progress. UX authority is [docs/design/ia.md](../../../../docs/design/ia.md).

## Current state
Release-app takeover and handback proof waits on ui-impl's Take control/Hand back palette path, then core-qa's re-proof.

## Built

- App shell on gpui-pre 0.3.9 and gpui-kit 0.8, Hull theme driving the kit, light and dark.
- Cmd-K palette, native menus, About window, new app icon. Palette actions include New work and Start, with unavailable reasons and current-project routing.
- Seat sidebar on kit `ListItem`, with an Inbox row.
- Runtime seat projection (`AppSeat::from_runtime`) and Runtime-owned terminal PTY transport, with bounded output and start receipts, allowlisted child environment, nonblocking input, resize and session lifecycle. App terminal adapter reads the current Runtime session and incrementally polls bounded output without starting a process.
- [Seat-view module boundaries](../../../../docs/architecture/seat-view-ui.md): transcript and terminal/control in separate child entities, ui-impl owns shell and module wiring. Terminal transport ownership in terminal.md is aligned to core-impl, with app terminal UI owned by core-impl-3.
- Seat-view UI mounted in the shell with typed selection epochs, header and Transcript/Terminal tabs, bounded transcript composition, explicit control request/acquire/handback flow with lease confined to the control owner. Terminal refreshes use session-scoped cursors every second while a live Terminal tab is open, discard stale targets, and cap rendered output at 256 KiB.
- Project-home data model and adapter preserve independent roster, seat-view, and Needs you results, plus honest per-currency cost coverage. Project Home now shows the project header, Needs you, and Seats from Runtime data.
- `AppSeat::current_task` carries the available runtime task title into seat rows; seats without a task show only their name.
- Bounded transcript adapter and virtualized variable-height view with explicit snapshot position, paged continuation, and GPUI tail-follow scroll state.
- Durable project-list Runtime API with root-aware create, rename, archive/restore, reorder, and bounded active-first pagination. App adapter supports selected-project rebinding without a second Runtime host.
- Sidebar project list loads bounded pages and supports selecting, creating from a native folder picker, renaming, archiving/restoring, and reordering projects. The Inbox row shows an unanswered count only after the full active-project list and count are loaded, with loading and failure kept distinct from zero. The default project label comes from the actual data directory.
- Capture runs (`--capture-fixture`) honor `HULL_APPEARANCE` and `HULL_INCREASE_CONTRAST` in release builds, across the shell, Inbox, transcript and About, so grades cover dark mode on the release binary.
- Slice 04 sidebar acceptance fixes: Inbox omits the seat header, seat rows show task titles or seat names and are nested under projects, project creation lives in the Projects header, and loading skeletons no longer coexist with the empty state. Verified with seeded Runtime captures in light and dark and 117 passing app tests.
- Slice 04 sidebar/project-home polish: project-home spacing uses shared theme tokens, and project decision, seat, and sidebar rows use accessible buttons with selected/hover/focus behavior and native keyboard activation. Seat status is derived from the existing runtime snapshot projection. Verified with the documented Runtime-backed light/dark capture flow using a copied synthetic `cap407a` database; the original scratch data was not changed. App clippy and tests pass (120 tests).
- Slice 04 whole-app project-home follow-up: compact project identity, live working/idle totals, role-adjacent seat rows, idle/new activity text, decision actions, and secondary New work affordance. Captured from commit `05ba284d9116e9a73794d40ac2adafb66c5e2163` using `/Users/light/.hull-target/debug/hull-app`; seeded wide light/dark and compact light/dark captures show `1 working · 3 idle`. App clippy and all 123 tests pass.
- New Work composer follow-up: centered reusable composer pill with project and seat chips, honest model availability, empty/active send states, retry feedback, and keyboard submission. Send is disabled until an ask and eligible seat are available; a typed ask without a seat gets a concise recovery hint. Focused tests cover line growth, empty/ready/no-seat/sending/missing-handler states, and Cmd-Enter. Captured from the pinned app build in wide light/dark and compact light using scratch Runtime data. App clippy and tests pass (129 tests).
- Starting work restores focus to the shell after the composer closes, so Cmd-K opens the command palette while the seat is running. Verified with the focus-containment regression and window-only Running and Idle captures.
- Sidebar follow-up: move Hull/project switching into a keyboard-accessible sidebar trigger, add project selection/add flow and appearance/about/quit menu items, refine project and seat row hierarchy, and show connected provider usage rings from the Runtime snapshot with unknown values displayed as a dash. Settings stays omitted because no settings destination exists. Runtime captures use scratch data with only the OpenAI route enabled; no credentials are read. Light/dark captures show the unknown OpenAI footer state.

## Acceptance gaps

- [x] A selected seat shows its latest completed run transcript when no run is active. Implemented with a Runtime-backed latest-run lookup and transcript fallback in the seat view; final app tests are part of this PR's validation.
- [x] Take-over and handback through the command palette. Verified in a release-app capture against a fresh copy of the idle Northstar database: Take control pauses automatic delivery after the running task completes, Hand back control is enabled while the human lease is held, and selecting it returns the seat to Observing. Window-only evidence is in `/Users/light/.jcode/scratch/hull-palette-control-actions-20261025/captures/verified-control-flow`. Typing guard and exactly-once held-message replay remain unproven in the app path; `record_held_delivery` and `submit_held_delivery` are still test-only.
- [x] Project Home seat-chip status dots match the sidebar status colors. Verified in seeded light and dark captures and reviewer confirmation.
- [ ] Sidebar project switcher open-state light/dark evidence. Runtime light/dark captures verify the closed switcher and unknown OpenAI usage footer, but the off-screen capture runner did not activate the menu trigger; closed-menu screenshots are not represented as open-state evidence.
- [ ] Release-app proof remains incomplete. On 2026-10-25, the exact merged-main release build with an empty isolated data root and no route showed the expected `Model unavailable` state. Cmd+Enter was refused with `No available seat. Choose a seat or try again later.` and created no task or seat. Window-only evidence is in `/Users/light/.jcode/scratch/hull-slice04-337bc7c-5d50a0a14db4d33d487009d0f847bdbb7f6611789f0583a37ecdae75e188acf0/captures`. No Keychain or real provider was used.
- [ ] Project menu light/dark evidence. The current capture flow did not activate the overflow control, so an open-menu capture remains unverified and must not be represented by the closed-menu images.
- [x] Release-app proof: on 2026-10-25, the merged feature release binary ran against a fresh isolated Northstar database copy and the loopback GPT-6-Luna-compatible fake route. The capture shows a live Running seat, Take control selection, acquired control with automatic delivery paused, enabled Hand back control, and return to Observing. Evidence is in `/Users/light/.jcode/scratch/hull-palette-control-actions-20261025/captures/verified-control-flow`. This covers palette takeover and handback only; typing guard and held-message replay remain unproven in the app path.
- Proven: real low-OAuth run through `hull -p`; auth-type route-selection test passed.

## Next, in order

1. Complete projects-first sidebar navigation: show per-project Needs you, Active work and Seats sections, plus drag and keyboard reordering. Project CRUD, bounded loading, Inbox count, and loading/error/empty states are built.
2. Resolve remaining Slice 04 acceptance follow-ups with their owners, then regrade. Seat view and sidebar pass; Inbox and transcript follow-ups remain with core-impl and core-impl-2.
