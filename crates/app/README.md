# hull-app

The macOS GPUI viewport: renders Runtime projections and submits intent methods.

- Entry: [src/main.rs](src/main.rs) and [shell.rs](src/shell.rs); one view per destination
  (`seat_view`, `decisions_view`, `routines_view`, `project_home`, `hull_conversation`).
- Allowed deps: `hull-core`, `hull-runtime`, plus gpui and the surface-only crates.
- Tokens in [theme.rs](src/theme.rs); actions in [keymap.rs](src/keymap.rs); shared states in
  [components/list_state.rs](src/components/list_state.rs).
- Screens and references: [docs/design/ia.md](../../docs/design/ia.md). Evidence: `scripts/ui-capture`.
- Trap: never name `hull_store` types or hold an operational queue here. Selection, scroll and
  focus are presentation state and must not wake a seat.

## Slow replies

Use Console or run `/usr/bin/log show --last 1h --predicate 'subsystem == "com.hull.desktop.app" AND category == "Timing"'`. Group events by process and turn. The turn number lasts only within this process. Times are milliseconds. A retry records its scheduled delay. If input counting was skipped, no count event appears. System log retention varies. Only fixed stage names, process-local turn numbers and milliseconds go to this category.
