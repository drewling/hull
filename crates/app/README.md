# hull-app

The macOS GPUI viewport: renders Runtime projections and submits intent methods.

- Entry: [src/main.rs](src/main.rs) and [shell.rs](src/shell.rs); one view per destination
  (`seat_view`, `decisions_view`, `routines_view`, `project_home`, `hull_conversation`).
- Allowed Hull deps: `hull-core`, `hull-runtime`, and optional `hull-voice` for
  dictation, plus GPUI and surface-only crates.
- Tokens in [theme.rs](src/theme.rs); actions in [keymap.rs](src/keymap.rs); shared states in
  [components/list_state.rs](src/components/list_state.rs).
- Follow the [app map](../../docs/design/ia.md) and [capture guide](../../scripts/ui-capture/README.md) when reviewing UI changes.
- Trap: never name `hull_store` types or hold an operational queue here. Selection, scroll and
  focus are presentation state and must not wake a seat.
