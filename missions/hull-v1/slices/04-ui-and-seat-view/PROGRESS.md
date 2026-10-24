# Progress: UI and seat view

State 2026-10-23: in progress. UX authority is [docs/design/ia.md](../../../../docs/design/ia.md).

## Built

- App shell on gpui-pre 0.3.9 and gpui-kit 0.8, Hull theme driving the kit, light and dark.
- Cmd-K palette, native menus, About window, new app icon.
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

## Acceptance gaps

- [x] A selected seat shows its latest completed run transcript when no run is active. Implemented with a Runtime-backed latest-run lookup and transcript fallback in the seat view; final app tests are part of this PR's validation.
- [x] Take-over, typing guard, handback and exactly-once held-message replay. Proven by `seat_view::tests::taking_control_protects_held_delivery_until_handback_and_replays_once` using rendered GPUI actions, a gated fake provider stream, durable rejection while controlled, handback, and receipt replay without a second dispatch. The separate release-app click-through remains under core-qa review.
- [x] Project Home seat-chip status dots match the sidebar status colors. Verified in seeded light and dark captures and reviewer confirmation.
- [ ] Project menu light/dark evidence. The current capture flow did not activate the overflow control, so an open-menu capture remains unverified and must not be represented by the closed-menu images.
- [ ] Release-app proof remains incomplete. On 2026-10-24, the current-main release app opened the copied QA scratch project and `scripts/ui-capture` showed a typed `Count to 15 one per line` prompt, Auto assignment, configured `gpt-6-luna`, and an enabled Start button. The Model unavailable display gap is fixed by #438. Two separate keyboard findings remain: (1) Cmd+Enter did not dispatch even though Cmd+K reached the app in the same build; pre-submit and post-submit captures were byte-identical, and read-only SQLite remained at one pre-existing `hi` task/run. This may be a composer shortcut bug, not merely dropped input. (2) The command palette search for `start` returned no matches, and there is no Start / New work action there, leaving no palette keyboard path to dispatch work. Tab-only captures were byte-identical, so Tab navigation is not proven. No Keychain or permission prompt reappeared. Still unproven in the release app: real Luna composer dispatch, Cmd-Enter submission, Tab navigation, streaming takeover, typing guard, handback, and held-message replay. The real Luna CLI/provider proof is separately recorded in Slice 05 and PR #436. Current-main captures and frame-comparison evidence are attached to the QA proof PR.
- Proven: real low-OAuth run through `hull -p`; auth-type route-selection test passed.

## Next, in order

1. Complete projects-first sidebar navigation: show per-project Needs you, Active work and Seats sections, plus drag and keyboard reordering. Project CRUD, bounded loading, Inbox count, and loading/error/empty states are built.
2. Resolve remaining Slice 04 acceptance follow-ups with their owners, then regrade. Seat view and sidebar pass; Inbox and transcript follow-ups remain with core-impl and core-impl-2.
