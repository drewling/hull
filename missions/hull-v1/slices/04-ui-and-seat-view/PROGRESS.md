# Progress: UI and seat view

State 2026-10-23: in progress. UX authority is [docs/design/ia.md](../../../../docs/design/ia.md).

## Built

- App shell on gpui-pre 0.3.9 and gpui-kit 0.8, Hull theme driving the kit, light and dark.
- Cmd-K palette, native menus, About window, new app icon.
- Seat sidebar on kit `ListItem`, with an Inbox row.
- Runtime seat projection (`AppSeat::from_runtime`) and Runtime-owned terminal PTY transport, with bounded output and start receipts, allowlisted child environment, nonblocking input, resize and session lifecycle. App terminal adapter reads the current Runtime session and incrementally polls bounded output without starting a process.
- [Seat-view module boundaries](../../../../docs/architecture/seat-view-ui.md): transcript and terminal/control in separate child entities, ui-impl owns shell and module wiring. Terminal transport ownership in terminal.md is aligned to core-impl, with app terminal UI owned by core-impl-3.
- Seat-view UI mounted in the shell with typed selection epochs, header and Transcript/Terminal tabs, bounded transcript composition, explicit control request/acquire/handback flow with lease confined to the control owner. Terminal refreshes use session-scoped cursors every second while a live Terminal tab is open, discard stale targets, and cap rendered output at 256 KiB.
- Project-home data model and adapter preserve independent roster, seat-view, and Needs you results, plus honest per-currency cost coverage. The project-home screen composition remains upcoming.
- `AppSeat::current_task` carries the available runtime task title into seat rows, ahead of the role, with a `No current task` fallback.
- Bounded transcript adapter and virtualized variable-height view with explicit snapshot position, paged continuation, and GPUI tail-follow scroll state.
- Durable project-list Runtime API with root-aware create, rename, archive/restore, reorder, and bounded active-first pagination. App adapter supports selected-project rebinding without a second Runtime host.
- Capture runs (`--capture-fixture`) honor `HULL_APPEARANCE` and `HULL_INCREASE_CONTRAST` in release builds, across the shell, Inbox, transcript and About, so grades cover dark mode on the release binary.

## Next, in order

1. Projects-first sidebar: Inbox on top, projects that expand to Needs you, Active work, Seats. Add, inline rename, hover menu, drag, keyboard, empty/loading/error states.
2. Project home per the "Project home layout" section of ia.md: compose the available model into a centered single-column view with header, Needs you and Seats first. Active work and Recently done wait for a per-project mission and thread projection.
3. Fix the 2026-10-24 designer grade fails, owners told: sidebar copy and group shape (ui-impl), Inbox reachability and focus ring weight (ui-impl), seat header copy and duplicate Control button (core-impl-3). Regrade after they land.
