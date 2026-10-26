# hull-app

The macOS GPUI viewport. Start at [src/main.rs](src/main.rs) and [shell.rs](src/shell.rs). Views render Runtime projections and submit commands, not their own operational queue.

- [runtime_data](src/runtime_data): host bootstrap and view adapters.
- [seat_view.rs](src/seat_view.rs), [transcript.rs](src/transcript.rs), [terminal.rs](src/terminal.rs) and [control_bar.rs](src/control_bar.rs): seat presentation and input controls.
- [project_home.rs](src/project_home.rs), [decisions_view.rs](src/decisions_view.rs) and [routines_view.rs](src/routines_view.rs): work surfaces.
- [theme.rs](src/theme.rs): shared visual tokens and interaction styling.

The intended boundary is core values plus the Runtime facade. At the start of the [quality pass](../../missions/hull-v2/QUALITY-PASS.md), Cargo still lists a Store dependency and a provider dev-dependency. A1 removes these, this guide does not claim that refactor has landed.

Selection, scroll, follow-latest and focus are presentation state. They never grant a control lease, wake a seat or make a restored terminal process live. Cursor gaps rebuild projections, provisional output cannot replace durable history, and unavailable artifacts remain visible rather than becoming empty success.

Start UI work from [the information architecture](../../docs/design/ia.md). Use [scripts/ui-capture](../../scripts/ui-capture) for window-only evidence. Feature acceptance belongs in its slice SPEC and PROGRESS, not this source map.
