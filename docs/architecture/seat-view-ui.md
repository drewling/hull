# Seat view integration boundaries

2026-10-23 reset, slice 04. Job: watch a seat, take over, hand back. UX authority: [ia.md](../design/ia.md). This split lets the three implementation seats build without editing the same shell.

## Files and owners

Paths below are relative to `crates/app/src/`.

| Owner | Files | Responsibility |
|---|---|---|
| ui-impl | `shell.rs`, `main.rs`, `sidebar.rs` | Project/seat selection, sidebar, shell focus, palette routing, all module registrations and final shell wiring. |
| core-impl-2 | `transcript.rs`, `runtime_data/transcript.rs` | `TranscriptView` entity, variable-height list, paging, follow-latest, scroll anchor and transcript adapter. |
| core-impl-3 | `seat_view.rs`, `runtime_data/seat_control.rs` | `SeatView` composition, one chat surface, header, composer control flow and Runtime adapters. |
| core-impl | `fixtures.rs` task-title projection | Existing assignment. Other seats consume the projected title, do not independently change this file. |

Only ui-impl edits `runtime_data/bootstrap.rs` and `runtime_data/mod.rs` for registration. Adapter authors send exact declarations/re-exports to ui-impl. Use the existing `bootstrap.rs` pattern for `transcript` and `seat_control`; these are children of bootstrap, like `decisions`, so their `impl RuntimeProjectData` can use its private executor/runtime/read tracker without exposing raw Runtime to views. Re-export public adapter result types through bootstrap then runtime_data when needed. Do not register these files as sibling modules as well.

## Shared types and call boundary

- Keep `hull_core::SeatView` as the complete selected-seat DTO, importing it as `RuntimeSeatView` where it conflicts with the GPUI entity name. It already carries typed project/seat IDs, generation, task, run, model route, usage and delivery state. Do not reconstruct authority from `AppSeat.id`, row index or display strings.
- core-impl-3 defines the only new shared identity type in `seat_view.rs`: `SeatViewTarget { project: ProjectId, seat: SeatId, epoch: u64 }`, crate-visible, `Clone + Copy + Debug + Eq + PartialEq`. The shell increments the epoch on every project/seat selection, including A-to-B-to-A. Each child request also captures the current run/session/generation relevant to that operation and rejects a completion whose target or operation identity changed.
- ui-impl retains the canonical selected runtime DTO alongside the display snapshot before `AppSnapshot::from_runtime` consumes it. `AppSeat` remains sidebar display data, not a control capability.
- `SeatView` owns `Entity<TranscriptView>`, the seat composer and header. Its construction and target-update inputs are `RuntimeProjectData`, `SeatViewTarget` and `RuntimeSeatView`, with normal GPUI window/context arguments. The transcript manages paging and scroll state. Updating status for the same target must not recreate the transcript list.
- `TranscriptView` exposes construction and `set_target` with those three inputs. core-impl-2 sends the exact Rust signatures to core-impl-3 and ui-impl. Transcript consumes `hull_runtime::{TranscriptContentPage, TranscriptMessageBlock}` and `hull_core::TranscriptCursor`, not a second transcript schema. Cursor boundaries and committed artifact verification remain runtime-owned.
- Control state uses existing `SeatDeliveryControl`, `SeatControlAcquisition` and `ControlLease`. Only the control owner retains the lease in memory. No lease in shell/sidebar snapshots, Debug output or persistence. Requesting takeover is not acquiring it. Unknown or pending state is read-only. Handback and project/seat changes close local input admission immediately, while Runtime remains the authority for actual release and input validation.
- Terminal transport is specified in terminal.md but is not implemented or exported on current main (`67c9328`). core-impl owns that runtime transport after its task-title PR. core-impl-3 integrates the agreed facade, never pretends snapshot data contains a terminal or creates a view-owned PTY. View attach observes, never implicitly starts a process. Missing session, ended output, retention gap and read failure remain distinct. Do not treat PTY bytes as durable transcript messages.

## Wiring without collisions

1. ui-impl registers root modules `seat_view` and `transcript` in `main.rs`. Adapter authors send exact public signatures directly, not patches to shell.rs.
2. ui-impl retains the selected `Entity<seat_view::SeatView>` in both wide and narrow paths. Preserve shell-owned traffic-light spacing and outer pane focus behavior, not duplicate headers.
3. Cmd-Shift-T and palette takeover route to the same control action as the header/composer control flow.
4. Project/seat replacement updates the target and DTO before applying asynchronous results. Detach cancels view tasks/subscriptions and forgets local input capability.

This note supersedes the pre-reset app file ownership paragraph in terminal.md, not its Runtime transport safety contract. Implementation acceptance remains the slice's real app checks, not this note.

## Sources inspected

- Local Zed: `crates/agent_ui/src/conversation_view.rs` (entity composition and view-owned list state), `crates/gpui/src/elements/list.rs` (variable-height list state).
- Local Zeron: `crates/ui/src/terminal/mod.rs` (separate emulator, view and panel responsibilities). Read only, no code copied.
- Official [GPUI ListState docs](https://docs.rs/gpui/latest/gpui/struct.ListState.html), checked 2026-10-23: persistent view-owned state, logical scroll offset and splice APIs. Hull uses its pinned GPUI version, so implementers verify signatures against that version rather than changing dependencies.
- Hull: `runtime_data/bootstrap.rs`, `runtime_data/decisions.rs`, `core/src/seat_view.rs`, `runtime/src/seat_view.rs` and current shell detail placeholders.
