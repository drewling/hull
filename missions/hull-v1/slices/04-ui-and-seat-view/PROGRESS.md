# Progress: UI and seat view

State 2026-10-23: in progress. UX authority is [docs/design/ia.md](../../../../docs/design/ia.md).

## Built

- App shell on gpui-pre 0.3.9 and gpui-kit 0.8, Hull theme driving the kit, light and dark.
- Cmd-K palette, native menus, About window, new app icon.
- Seat sidebar on kit `ListItem`, with an Inbox row.
- Runtime seat projection (`AppSeat::from_runtime`), runtime-owned terminal PTY seam specified, transport implementation still needed.
- [Seat-view module boundaries](../../../../docs/architecture/seat-view-ui.md): transcript and terminal/control in separate child entities, ui-impl owns shell and module wiring. Terminal transport ownership in terminal.md is aligned to core-impl, with app terminal UI owned by core-impl-3.
- `AppSeat::current_task` carries the available runtime task title into seat rows, ahead of the role, with a `No current task` fallback.
- Bounded transcript adapter and virtualized variable-height view with explicit snapshot position, paged continuation, and GPUI tail-follow scroll state.

## Next, in order

1. Projects-first sidebar per ia.md: Inbox on top, projects that expand to Needs you, Active work, Seats. Add, inline rename, hover "..." menu, drag, keyboard, empty/loading/error states.
2. Seat rows lead with the current task title. `AppSeat::from_runtime` drops `SeatView.current_task`; carry it through.
3. Seat view, remaining: header and tabs, Terminal tab, control bar (Take control, Hand back, typing guard). Transcript tab is implemented in part A.
4. Project home per the "Project home layout" section of ia.md: header, Needs you and Seats first. Active work and Recently done wait for a per-project mission and thread projection.
5. Designer native grade against Zed and Zeron, light and dark, wide and rail. Fix fails.
