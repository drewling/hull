# Seat view integration boundaries

Job: watch a seat and talk to it. The approved [seat screen](../design/screens/seat-view.md) is one chat with inline tool output.

## Presentation and identity

- Shell owns project and seat selection and retains the selected Runtime DTO. `AppSeat` is sidebar display data, not a control capability.
- `SeatViewTarget` carries project, seat and selection epoch. Every selection, including A-to-B-to-A, changes the epoch. Async operations retain their run/session/generation identity and reject stale completions.
- SeatView composes the header, saved plan, conversation and composer. Transcript paging, follow-latest, focus and scroll state belong to retained view entities. A status refresh must not recreate the conversation.
- Consume Runtime transcript DTOs and cursors rather than inventing another message schema. Durable cursor order and artifact verification stay Runtime-owned. Tool output appears in the conversation, not a separate terminal screen.

## Seat messages

Seat chat is ordinary conversation. There is no takeover, hand-back, control lease or separate held-delivery path. The composer remains available while a seat is working; a message sent mid-run is delivered on the next turn. Automatic messages update the transcript without replacing the user's unsent draft.

The target Runtime entry point is `Runtime::send_message_to_seat`: user, Lead and Helper messages use the same path.
A user send is a seat send; an idle seat starts work and a busy seat receives the message on its next turn.
Persist accepted messages and retain drafts across restart without a separate per-message artifact file.
Remove held delivery, control-revision and generation pins on user sends, and the separate CLI held path.
Today active chat calls `Runtime::deliver_seat_message_with_seat_model_selection` from `crates/app/src/runtime_data/bootstrap/seat_message.rs`; idle chat starts via `bootstrap.rs`. Agent delegation and first instructions use `crates/runtime/src/tools/delegation.rs` and `team_composition.rs`; CLI uses `crates/runtime/src/cli/seat_send.rs`. These are migration targets, not callers of the proposed function yet.

Changing seats cancels view tasks and rejects stale results. Viewing a seat does not start work; sending a message follows the ordinary seat-chat path.

Concrete module registrations and signatures live in [the App source](../../crates/app/README.md). Feature proof remains in slice 04, not this integration note.
