# Progress: UI and seat view

State 2026-10-23: in progress. UX authority is [docs/design/ia.md](../../../../docs/design/ia.md).

## Built

- App shell on gpui-pre 0.3.9 and gpui-kit 0.8, Hull theme driving the kit, light and dark.
- Cmd-K palette, native menus, About window, new app icon.
- Seat sidebar on kit `ListItem`, with an Inbox row.
- Runtime seat projection (`AppSeat::from_runtime`), runtime-owned terminal PTY seam.
- `AppSeat::current_task` carries the available runtime task title into the app seat projection.

## Next, in order

1. Projects-first sidebar per ia.md: Inbox on top, projects that expand to Needs you, Active work, Seats. Add, inline rename, hover "..." menu, drag, keyboard, empty/loading/error states.
2. Seat rows lead with the current task title. `AppSeat::current_task` now carries the available title; ui-impl can render it ahead of the seat role.
3. Seat view: header, Transcript tab (variable-height, follow-latest, stable scroll), Terminal tab, control bar (Take control, Hand back, typing guard).
4. Project home per ia.md.
5. Designer native grade against Zed and Zeron, light and dark, wide and rail. Fix fails.
