//! Host conversation stream events and durable-history reconciliation.

use hull_core::CommandId;
use hull_runtime::{
    HostConversationStreamEvent, HostConversationStreamUpdate, HostConversationTurn,
    HostConversationTurnState,
};
use std::{collections::HashSet, time::Duration};

use crate::shell::runtime_data::HullConversationController;

use super::{HullConversationView, UNADMITTED_TURN_FAILURE};

#[derive(Clone, Copy, Debug)]
pub(super) struct StreamSnapshot {
    pub command: CommandId,
    pub generation: u64,
    pub last_sequence: u64,
    pub reconciling: bool,
}

pub(super) enum StreamAction {
    Ignore,
    Append(String),
    Reconcile,
    Settle(HostConversationTurn),
}

pub(super) fn reduce_event(
    mut snapshot: StreamSnapshot,
    active_generation: u64,
    event: HostConversationStreamEvent,
) -> (StreamSnapshot, StreamAction) {
    if snapshot.generation != active_generation || event.command_id != snapshot.command {
        return (snapshot, StreamAction::Ignore);
    }

    match event.update {
        HostConversationStreamUpdate::TurnSettled(turn) if turn.command_id == snapshot.command => {
            snapshot.last_sequence = snapshot.last_sequence.max(event.sequence);
            (snapshot, StreamAction::Settle(turn))
        }
        HostConversationStreamUpdate::TurnSettled(_) => (snapshot, StreamAction::Ignore),
        HostConversationStreamUpdate::ReconcileRequired => {
            snapshot.reconciling = true;
            (snapshot, StreamAction::Reconcile)
        }
        HostConversationStreamUpdate::TextDelta(_) if snapshot.reconciling => {
            (snapshot, StreamAction::Ignore)
        }
        HostConversationStreamUpdate::TextDelta(_) if event.sequence <= snapshot.last_sequence => {
            (snapshot, StreamAction::Ignore)
        }
        HostConversationStreamUpdate::TextDelta(_)
            if event.sequence != snapshot.last_sequence.saturating_add(1) =>
        {
            snapshot.reconciling = true;
            (snapshot, StreamAction::Reconcile)
        }
        HostConversationStreamUpdate::TextDelta(text) => {
            snapshot.last_sequence = event.sequence;
            (snapshot, StreamAction::Append(text))
        }
    }
}

pub(super) fn reduce_lag(mut snapshot: StreamSnapshot) -> (StreamSnapshot, StreamAction) {
    snapshot.reconciling = true;
    (snapshot, StreamAction::Reconcile)
}

pub(super) enum HistoryAction {
    Poll(HostConversationTurn),
    Replace(HostConversationTurn),
    Missing,
    ShowUnavailable,
}

pub(super) fn submission_error_needs_reconciliation(
    submitted_command: CommandId,
    submitted_generation: u64,
    active_command: Option<CommandId>,
    active_generation: u64,
    turn: Option<&HostConversationTurn>,
) -> bool {
    submitted_generation == active_generation
        && active_command == Some(submitted_command)
        && !turn.is_some_and(|turn| {
            turn.command_id == submitted_command && turn.state != HostConversationTurnState::Pending
        })
}

pub(super) fn reduce_history(result: Result<Option<HostConversationTurn>, ()>) -> HistoryAction {
    match result {
        Ok(Some(turn)) if turn.state == HostConversationTurnState::Pending => {
            HistoryAction::Poll(turn)
        }
        Ok(Some(turn)) => HistoryAction::Replace(turn),
        Ok(None) => HistoryAction::Missing,
        Err(()) => HistoryAction::ShowUnavailable,
    }
}

#[derive(Clone, Copy)]
pub(super) enum StreamDisposition {
    Ignored,
    Applied,
    Reconcile,
    Settled,
}

#[derive(Clone, Copy)]
pub(super) enum ReconcileResult {
    Pending,
    Settled,
    Unavailable,
}

impl HullConversationView {
    pub(super) fn start_stream(
        &mut self,
        command: CommandId,
        mut events: tokio::sync::broadcast::Receiver<HostConversationStreamEvent>,
        generation: u64,
        cx: &mut gpui::Context<Self>,
    ) {
        let controller = self.controller.clone();
        let weak = cx.entity().downgrade();
        let _ = self.stream_task.replace(cx.spawn(async move |this, cx| {
            let mut backoff = Duration::from_secs(1);
            let mut receiver_closed = false;
            loop {
                if !stream_is_relevant(&weak, cx, command, generation) {
                    break;
                }
                let wake = tokio::select! {
                    event = events.recv(), if !receiver_closed => match event {
                        Ok(event) if event.command_id == command => {
                            let disposition = this
                                .update(cx, |this, cx| {
                                    this.apply_stream_event(command, generation, event, cx)
                                })
                                .unwrap_or(StreamDisposition::Ignored);
                            match disposition {
                                StreamDisposition::Settled => StreamWake::Settled,
                                StreamDisposition::Reconcile => StreamWake::Reconcile,
                                StreamDisposition::Ignored | StreamDisposition::Applied => {
                                    StreamWake::Continue
                                }
                            }
                        }
                        Ok(_) => StreamWake::Continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamWake::Reconcile
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            receiver_closed = true;
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamWake::Reconcile
                        }
                    },
                    () = tokio::time::sleep(backoff) => {
                        if stream_needs_reconciliation(&weak, cx, command, generation) {
                            StreamWake::Reconcile
                        } else {
                            StreamWake::Timer
                        }
                    }
                };
                match wake {
                    StreamWake::Settled => break,
                    StreamWake::Continue => {}
                    StreamWake::Timer => backoff = Duration::from_secs(1),
                    StreamWake::Reconcile => {
                        match reconcile_stream(&weak, &controller, command, generation, cx).await {
                            ReconcileResult::Settled => break,
                            ReconcileResult::Pending | ReconcileResult::Unavailable => {
                                backoff = (backoff * 2).min(Duration::from_secs(8));
                            }
                        }
                    }
                }
            }
        }));
    }
}

#[derive(Clone, Copy)]
enum StreamWake {
    Continue,
    Reconcile,
    Settled,
    Timer,
}

fn stream_is_relevant(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) -> bool {
    view.update(cx, |view, _| {
        view.streaming_command == Some(command) && view.stream_generation == generation
    })
    .unwrap_or(false)
}

fn stream_needs_reconciliation(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) -> bool {
    view.update(cx, |view, _| {
        view.streaming_command == Some(command)
            && view.stream_generation == generation
            && view.stream_reconciling.contains(&command)
    })
    .unwrap_or(false)
}

fn mark_stream_reconciling(
    view: &gpui::WeakEntity<HullConversationView>,
    cx: &mut gpui::AsyncApp,
    command: CommandId,
    generation: u64,
) {
    let _ = view.update(cx, |view, cx| {
        if view.streaming_command == Some(command) && view.stream_generation == generation {
            let snapshot = StreamSnapshot {
                command,
                generation,
                last_sequence: view.stream_sequence,
                reconciling: view.stream_reconciling.contains(&command),
            };
            let (snapshot, _) = reduce_lag(snapshot);
            view.stream_reconciling = HashSet::from([command]);
            view.stream_sequence = snapshot.last_sequence;
            view.streaming_text.clear();
            view.refresh_turn_row(command);
            cx.notify();
        }
    });
}

pub(super) async fn reconcile_stream(
    view: &gpui::WeakEntity<HullConversationView>,
    controller: &HullConversationController,
    command: CommandId,
    generation: u64,
    cx: &mut gpui::AsyncApp,
) -> ReconcileResult {
    let state = view
        .update(cx, |view, _| {
            (
                view.streaming_command == Some(command) && view.stream_generation == generation,
                view.send_completed_for == Some(command),
            )
        })
        .unwrap_or((false, false));
    if !state.0 {
        return ReconcileResult::Settled;
    }
    if !state.1 {
        return ReconcileResult::Pending;
    }

    match controller.load_turn_after_store_idle(command).await {
        Ok(Some(turn)) => view
            .update(cx, |view, cx| {
                view.apply_history_action(command, generation, reduce_history(Ok(Some(turn))), cx)
            })
            .unwrap_or(ReconcileResult::Unavailable),
        Ok(None) => {
            let submitted_draft = view
                .update(cx, |view, _| {
                    view.unadmitted_recovery_text(command, generation)
                })
                .ok()
                .flatten();
            let Some(submitted_draft) = submitted_draft else {
                return view
                    .update(cx, |view, cx| {
                        view.apply_history_action(command, generation, HistoryAction::Missing, cx)
                    })
                    .unwrap_or(ReconcileResult::Unavailable);
            };

            match controller
                .record_unadmitted_host_conversation_turn(
                    command,
                    submitted_draft.clone(),
                    UNADMITTED_TURN_FAILURE.to_owned(),
                )
                .await
            {
                Ok(outcome) => view
                    .update(cx, |view, cx| {
                        view.apply_unadmitted_recovery(
                            command,
                            generation,
                            outcome,
                            &submitted_draft,
                            cx,
                        )
                    })
                    .unwrap_or(ReconcileResult::Unavailable),
                Err(_) => view
                    .update(cx, |view, cx| {
                        view.apply_history_action(
                            command,
                            generation,
                            HistoryAction::ShowUnavailable,
                            cx,
                        )
                    })
                    .unwrap_or(ReconcileResult::Unavailable),
            }
        }
        Err(_) => view
            .update(cx, |view, cx| {
                view.apply_history_action(command, generation, HistoryAction::ShowUnavailable, cx)
            })
            .unwrap_or(ReconcileResult::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(_seed: &str) -> CommandId {
        CommandId::new()
    }

    fn turn(command_id: CommandId, state: HostConversationTurnState) -> HostConversationTurn {
        HostConversationTurn {
            command_id,
            user_text: "hi".into(),
            assistant_text: Some("hello".into()),
            state,
            failure: None,
        }
    }

    #[test]
    fn late_submission_error_yields_to_terminal_turn_and_stale_generation() {
        let id = command("settled");
        for state in [
            HostConversationTurnState::Completed,
            HostConversationTurnState::Failed,
            HostConversationTurnState::Uncertain,
        ] {
            let terminal = turn(id, state);
            assert!(!submission_error_needs_reconciliation(
                id,
                7,
                Some(id),
                7,
                Some(&terminal),
            ));
        }

        assert!(!submission_error_needs_reconciliation(
            id,
            6,
            Some(id),
            7,
            None,
        ));
        let other = command("other");
        assert!(!submission_error_needs_reconciliation(
            id,
            7,
            Some(other),
            7,
            Some(&turn(other, HostConversationTurnState::Completed)),
        ));
        assert!(submission_error_needs_reconciliation(
            id,
            7,
            Some(id),
            7,
            Some(&turn(id, HostConversationTurnState::Pending)),
        ));
        assert!(submission_error_needs_reconciliation(
            id,
            7,
            Some(id),
            7,
            None,
        ));
    }

    fn event(
        command_id: CommandId,
        sequence: u64,
        update: HostConversationStreamUpdate,
    ) -> HostConversationStreamEvent {
        HostConversationStreamEvent {
            command_id,
            sequence,
            update,
        }
    }

    #[test]
    fn interleaved_and_stale_stream_events_do_not_change_the_active_turn() {
        let active = command("active");
        let other = command("other");
        let snapshot = StreamSnapshot {
            command: active,
            generation: 4,
            last_sequence: 0,
            reconciling: false,
        };

        let (next, action) = reduce_event(
            snapshot,
            4,
            event(
                other,
                1,
                HostConversationStreamUpdate::TextDelta("wrong".into()),
            ),
        );
        assert!(matches!(action, StreamAction::Ignore));
        assert_eq!(next.last_sequence, 0);

        let (_, action) = reduce_event(
            snapshot,
            5,
            event(
                active,
                1,
                HostConversationStreamUpdate::TextDelta("stale".into()),
            ),
        );
        assert!(matches!(action, StreamAction::Ignore));
    }

    #[test]
    fn duplicate_deltas_are_ignored_and_gaps_reconcile_before_later_text() {
        let id = command("gap");
        let snapshot = StreamSnapshot {
            command: id,
            generation: 1,
            last_sequence: 1,
            reconciling: false,
        };

        let (_, action) = reduce_event(
            snapshot,
            1,
            event(
                id,
                1,
                HostConversationStreamUpdate::TextDelta("duplicate".into()),
            ),
        );
        assert!(matches!(action, StreamAction::Ignore));

        let (snapshot, action) = reduce_event(
            snapshot,
            1,
            event(id, 3, HostConversationStreamUpdate::TextDelta("gap".into())),
        );
        assert!(matches!(action, StreamAction::Reconcile));
        assert!(snapshot.reconciling);

        let (snapshot, action) = reduce_event(
            snapshot,
            1,
            event(
                id,
                4,
                HostConversationStreamUpdate::TurnSettled(turn(
                    id,
                    HostConversationTurnState::Completed,
                )),
            ),
        );
        assert!(matches!(action, StreamAction::Settle(_)));
        assert_eq!(snapshot.last_sequence, 4);
    }

    #[test]
    fn deltas_after_a_gap_do_not_trigger_repeated_history_reads() {
        let id = command("gap-flood");
        let snapshot = StreamSnapshot {
            command: id,
            generation: 1,
            last_sequence: 1,
            reconciling: false,
        };
        let (snapshot, action) = reduce_event(
            snapshot,
            1,
            event(id, 3, HostConversationStreamUpdate::TextDelta("gap".into())),
        );
        assert!(matches!(action, StreamAction::Reconcile));

        for sequence in 4..=6 {
            let (next, action) = reduce_event(
                snapshot,
                1,
                event(
                    id,
                    sequence,
                    HostConversationStreamUpdate::TextDelta("later".into()),
                ),
            );
            assert!(matches!(action, StreamAction::Ignore));
            assert!(next.reconciling);
        }
    }

    #[test]
    fn lagged_replay_polls_pending_then_replaces_with_terminal_history() {
        let id = command("replay");
        let snapshot = StreamSnapshot {
            command: id,
            generation: 2,
            last_sequence: 0,
            reconciling: false,
        };
        let (snapshot, action) = reduce_lag(snapshot);
        assert!(snapshot.reconciling);
        assert!(matches!(action, StreamAction::Reconcile));
        assert!(matches!(
            reduce_history(Ok(Some(turn(id, HostConversationTurnState::Pending)))),
            HistoryAction::Poll(_)
        ));
        assert!(matches!(
            reduce_history(Ok(Some(turn(id, HostConversationTurnState::Completed)))),
            HistoryAction::Replace(_)
        ));
        assert!(matches!(
            reduce_history(Ok(Some(turn(id, HostConversationTurnState::Failed)))),
            HistoryAction::Replace(_)
        ));
    }

    #[test]
    fn reconcile_required_suppresses_deltas_until_authoritative_uncertain_turn() {
        let id = command("reconcile");
        let snapshot = StreamSnapshot {
            command: id,
            generation: 2,
            last_sequence: 3,
            reconciling: false,
        };
        let (snapshot, action) = reduce_event(
            snapshot,
            2,
            event(id, 4, HostConversationStreamUpdate::ReconcileRequired),
        );
        assert!(snapshot.reconciling);
        assert!(matches!(action, StreamAction::Reconcile));

        let (_, action) = reduce_event(
            snapshot,
            2,
            event(
                id,
                5,
                HostConversationStreamUpdate::TextDelta("untrusted".into()),
            ),
        );
        assert!(matches!(action, StreamAction::Ignore));

        let (_, action) = reduce_event(
            snapshot,
            2,
            event(
                id,
                8,
                HostConversationStreamUpdate::TurnSettled(turn(
                    id,
                    HostConversationTurnState::Uncertain,
                )),
            ),
        );
        assert!(matches!(action, StreamAction::Settle(_)));
    }

    #[test]
    fn unavailable_history_is_distinct_from_a_confirmed_missing_turn() {
        assert!(matches!(
            reduce_history(Err(())),
            HistoryAction::ShowUnavailable
        ));
        assert!(matches!(reduce_history(Ok(None)), HistoryAction::Missing));
    }
}
