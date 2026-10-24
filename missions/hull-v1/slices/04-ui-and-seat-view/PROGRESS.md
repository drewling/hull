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
- Sidebar project list loads bounded pages and supports selecting, creating from a native folder picker, renaming, archiving/restoring, and reordering projects. The Inbox row shows an unanswered count only after the full active-project list and count are loaded, with loading and failure kept distinct from zero. The default project label comes from the actual data directory.
- Capture runs (`--capture-fixture`) honor `HULL_APPEARANCE` and `HULL_INCREASE_CONTRAST` in release builds, across the shell, Inbox, transcript and About, so grades cover dark mode on the release binary.

## Next, in order

1. Complete projects-first sidebar navigation: show per-project Needs you, Active work and Seats sections, plus drag and keyboard reordering. Project CRUD, bounded loading, Inbox count, and loading/error/empty states are built.
2. Project home per the "Project home layout" section of ia.md: compose the available model into a centered single-column view with header, Needs you and Seats first. Active work and Recently done wait for a per-project mission and thread projection.
3. Clear the slice 04 acceptance grade blockers (designer, 2026-10-24 on ffe7f25, owners told). Seat view passes.
   - ui-impl: Inbox shows the old placeholder seat header ("Ungrouped", "model unavailable", "cost unavailable"). Seat rows say "No c..." even when a task exists. Seats are not indented under their project, and "+ New project" sits between the project and its seats. Loading shows "No projects yet" alongside the skeleton rows.
   - core-impl (Inbox): the asker shows as a raw UUID. Accept appears with no proposal. Option labels end in a stray colon. Snooze is not in an action row.
   - core-impl-2: transcript truncation banner and role ordinals. Composer shows the dev "Schedule is unavailable..." copy and a validation error before anything is typed.
   Then regrade with `cargo run -p hull-runtime --example capture_seed -- <dir>` (it now also seeds two open questions) and `--data-dir <copy>`.
