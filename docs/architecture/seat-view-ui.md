# Seat view integration boundaries

Job: watch a seat, take over, hand back. The approved [seat screen](../design/screens/seat-view.md) is one chat, not Transcript and Terminal tabs.

## Presentation and identity

- Shell owns project and seat selection and retains the selected Runtime DTO. `AppSeat` is sidebar display data, not a control capability.
- `SeatViewTarget` carries project, seat and selection epoch. Every selection, including A-to-B-to-A, changes the epoch. Async operations retain their run/session/generation identity and reject stale completions.
- SeatView composes the header, saved plan, conversation and composer. Transcript paging, follow-latest, focus and scroll state belong to retained view entities. A status refresh must not recreate the conversation.
- Consume Runtime transcript DTOs and cursors rather than inventing another message schema. Durable cursor order and artifact verification stay Runtime-owned. Tool output appears in the conversation, not a separate terminal screen.

## Control and delivery

`SeatDeliveryControl`, `SeatControlAcquisition` and `ControlLease` describe different facts. Requesting takeover is not acquiring it. Only the control owner holds the lease in memory, never shell/sidebar snapshots, Debug output or persistence. Unknown or pending control does not authorize protected input.

Handback and target changes close local input admission immediately. Runtime validates actual release, current control revision, owner generation and each delivery. A queued message is not a sent message. Exact replay and partial flush results must remain visible. Typing into the chat drafts a message, it is not raw PTY input or proof that takeover succeeded.

View attachment observes existing work. It does not start a process, wake a seat, clear a hold or resurrect an old lease. Detach cancels view tasks and forgets local capability without pretending Runtime handback succeeded. The [terminal transport](terminal.md) remains a Runtime API, not a requirement for a second seat view.

Seat Undo is available from the header overflow and selected-seat palette when idle. After confirmation it asks Runtime to restore the newest retained file-mutation round, leaves externally changed paths untouched and shows per-path conflicts. It never claims to undo shell side effects.

Concrete module registrations and signatures live in [the App source](../../crates/app/README.md). Feature proof remains in slice 04, not this integration note.
