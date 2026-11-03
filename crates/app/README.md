# hull-app

The macOS GPUI viewport. Start at [src/main.rs](src/main.rs) and [shell.rs](src/shell.rs), which wires the app shell. Focused shell modules live in [shell/](src/shell): key handling, rendering, widgets, navigation, palette and project events. Views render Runtime projections and submit commands, not their own operational queue.

- [runtime_data](src/runtime_data): host bootstrap and view adapters.
- [seat_view.rs](src/seat_view.rs) and [transcript.rs](src/transcript.rs): seat presentation and input controls.
- [project_home.rs](src/project_home.rs), [decisions_view.rs](src/decisions_view.rs) and [routines_view.rs](src/routines_view.rs): work surfaces. Inbox proposal evidence and acceptance/rejection transitions live in [decisions_view/proposal_actions.rs](src/decisions_view/proposal_actions.rs); detail, answer-selection, proposal-rendering and presentation modules remain alongside it.
- [theme.rs](src/theme.rs): shared visual tokens and interaction styling.
- [keymap.rs](src/keymap.rs): named command actions, editable bindings and Settings > Shortcuts.
- [format.rs](src/format.rs) and [list_nav.rs](src/list_nav.rs): compact relative ages and list stepping. Current consumers include project-home ages and Inbox, palette and sidebar navigation.
- [components/list_state.rs](src/components/list_state.rs): shared loading/empty/error presentation, adopted by Routines only. Inbox, project home and seat view still build their own states.

Runtime-data loading keeps operational causes available for diagnostics without exposing them in UI copy. `ProjectLoadError::Runtime` retains its `RuntimeError` source, and `TaskFailed` retains the Tokio `JoinError` produced by failed async reads. Their `Display` text stays generic; views should map error variants to safe user-facing messages instead of rendering the cause. Busy and stopped-executor states carry no source cause.

The app uses core values and the Runtime facade, including for test fixtures. Store- and provider-backed operations and DTOs cross that facade, not direct Store/provider dependencies. See the [quality pass](../../missions/hull-v2/QUALITY-PASS.md) for remaining refactors.

Selection, scroll, follow-latest and focus are presentation state. They never grant a control lease, wake a seat or make a previously running process live. Cursor gaps rebuild projections, provisional output cannot replace durable history, and unavailable artifacts remain visible rather than becoming empty success.

Start UI work from [the information architecture](../../docs/design/ia.md). Use [scripts/ui-capture](../../scripts/ui-capture) for window-only evidence. Feature acceptance belongs in its slice SPEC and PROGRESS, not this source map.
