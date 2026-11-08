# Seat view integration boundaries

Job: watch a seat and talk to it. The approved [seat screen](../design/screens/seat-view.md) is one chat with inline tool output.

## Presentation and identity

- Shell owns project and seat selection and retains the selected Runtime DTO. `AppSeat` is sidebar display data, not a control capability.
- `SeatViewTarget` carries project, seat and selection epoch. Every selection, including A-to-B-to-A, changes the epoch. Async operations retain their run/session/generation identity and reject stale completions.
- SeatView composes the header, saved plan, conversation and composer. Transcript paging, follow-latest, focus and scroll state belong to retained view entities. A status refresh must not recreate the conversation.
- Consume Runtime transcript DTOs and cursors rather than inventing another message schema. Durable cursor order and artifact verification stay Runtime-owned. Tool output appears in the conversation, not a separate terminal screen.

## Seat messages

Seat chat is ordinary conversation. There is no takeover, hand-back, control lease or separate held-delivery path. While a seat is working, the composer disables sending, keeps the draft editable, and shows that the user can send when the run ends. No message is queued. Automatic messages update the transcript without replacing the user's unsent draft.

Keep the existing Runtime and Store seams for the persisted-send goal. App chat on an active task calls `Runtime::deliver_seat_message_with_seat_model_selection` from `crates/app/src/runtime_data/bootstrap/seat_message.rs`; an idle seat starts caller-created work through `bootstrap.rs`. Agent delegation and first instructions create work through `crates/runtime/src/tools/delegation.rs` and `team_composition.rs`; CLI sends use `crates/runtime/src/cli/seat_send.rs`. These paths use existing Generate and Store admission, with work execution inputs remaining the task's restart source. Do not add a public `Runtime::send_message_to_seat` API or new persistence machinery in Slice 14.

Store admission persists an initial user turn directly as a transcript message, not as a per-message transcript artifact. While the seat is busy, the unsent draft remains in the app's existing persisted draft path and is not admitted until the user retries after the run ends. Runtime does not hold a busy-seat message in memory. The user-send control-revision and generation pins are already absent; preserve human `ControlLease` semantics and policy CAS. The separate CLI held path is removed.

Changing seats cancels view tasks and rejects stale results. Viewing a seat does not start work; sending a message follows the ordinary seat-chat path.

Concrete module registrations and signatures live in [the App source](../../crates/app/README.md). Feature proof remains in slice 04, not this integration note.
