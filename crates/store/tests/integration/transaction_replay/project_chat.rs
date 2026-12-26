use super::*;
use crate::{admit_wake, ask_user, decision_record, decision_request, manual_answer, new_run, sql};
use hull_core::{
    Actor, AttemptId, DecisionId, DecisionScope, ProjectId, RunId, RunState, RunTarget, Scope,
    SeatId, WakeFailure, WakeId, WakeStopReason, WakeTarget,
};
use hull_store::{CreateDecisionForRunInput, NewRun, Store, StoreError, WakeIntent};
use tempfile::TempDir;

/// An answered question, raised by a chat run that has no source task, waiting to continue.
struct Chat {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    source_run: RunId,
    decision: DecisionId,
    wake: WakeIntent,
}

impl Chat {
    fn new() -> Self {
        let (directory, store, project, owner) = team();
        let task = TaskId::new();
        store
            .create_task(project, task, "Project chat", owner)
            .unwrap();
        let cancelled = sql(&directory).execute(
            "UPDATE tasks SET state='cancelled' WHERE id=?1",
            [task.to_string()],
        );
        assert_eq!(cancelled.unwrap(), 1);
        let source_run = RunId::new();
        let target = RunTarget::Project { project, task };
        crate::begin_run(&store, source_run, target, owner);
        let source_task = store.run_source_task(source_run, AttemptId::FIRST, owner);
        assert_eq!(source_task.unwrap(), None);
        let scope = DecisionScope::Project(Scope::of_project(project));
        let request = decision_request(scope, owner, None);
        let (decision, option) = (request.id, request.response_options[0].id);
        store
            .create_decision_for_run(CreateDecisionForRunInput {
                source: ask_user(&store, source_run, decision),
                actor: Actor::Seat(owner),
                owner,
                request,
                about_seat: None,
            })
            .unwrap();
        let answer = manual_answer(decision, option, Some(WakeId::new()));
        store.answer_decision(answer.clone()).unwrap();
        store.answer_decision(answer).unwrap();
        let mut wakes = crate::pending_wakes(&store, project).unwrap();
        assert_eq!(wakes.len(), 1);
        let wake = wakes.remove(0);
        Self {
            directory,
            store,
            project,
            owner,
            task,
            source_run,
            decision,
            wake,
        }
    }

    fn finish_source(&self, state: RunState) {
        self.store
            .finish_run(self.source_run, state, self.owner, None)
            .unwrap();
    }

    fn continuation(&self) -> NewRun {
        let target = RunTarget::Project {
            project: self.project,
            task: self.task,
        };
        new_run(target, self.owner)
    }

    fn assert_wake_refused(&self, store: &Store) {
        let replay = self.continuation();
        assert!(matches!(
            admit_wake(store, &replay, &self.wake),
            Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
        ));
        let record = store.run_record(Some(self.project), replay.id).unwrap();
        assert!(record.is_none());
        assert!(
            crate::pending_wakes(store, self.project)
                .unwrap()
                .is_empty()
        );
    }

    /// (state, stop reason, revision, attempts) of the project's one durable wake.
    fn stored_wake(&self) -> (String, Option<String>, u64, u64) {
        sql(&self.directory)
            .query_row(
                "SELECT state, stop_reason, revision, attempts, (SELECT count(*) FROM wake_intents) FROM wake_intents WHERE id=?1",
                [self.wake.id.to_string()],
                |row| {
                    assert_eq!(row.get::<_, i64>(4)?, 1, "expected exactly one durable wake");
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, i64>(2)?.cast_unsigned(),
                        row.get::<_, i64>(3)?.cast_unsigned(),
                    ))
                },
            )
            .unwrap()
    }

    fn defer(&self, revision: u64) -> Result<(), StoreError> {
        self.store
            .defer_wake(
                Some(self.project),
                self.wake.id,
                self.owner,
                revision,
                hull_core::Timestamp::now(),
                WakeFailure::Transient,
            )
            .map(drop)
    }
}

#[test]
fn answered_project_chat_wake_is_admitted_once_and_replay_after_reopen_is_rejected() {
    let mut chat = Chat::new();
    let target = WakeTarget::ProjectChat {
        project: chat.project,
        source_run: chat.source_run,
        seat: chat.owner,
    };
    assert_eq!(chat.wake.target, target);
    assert_eq!(chat.wake.decision, Some(chat.decision));
    assert_eq!(chat.wake.state, hull_store::WakeState::Pending);
    assert_eq!(chat.wake.revision, 0);
    chat.finish_source(RunState::Completed);
    admit_wake(&chat.store, &chat.continuation(), &chat.wake).unwrap();
    assert!(
        crate::pending_wakes(&chat.store, chat.project)
            .unwrap()
            .is_empty()
    );
    let (state, reason, _, attempts) = chat.stored_wake();
    assert_eq!((state.as_str(), reason, attempts), ("delivered", None, 1));
    drop(chat.store);
    chat.store = open_store(&chat.directory);
    chat.assert_wake_refused(&chat.store);
}

#[test]
fn interrupted_project_chat_stop_rejects_forged_fields_and_wrong_source_states() {
    let running = Chat::new();
    assert!(
        running
            .store
            .stop_interrupted_chat_wake(&running.wake)
            .is_err()
    );
    assert!(matches!(
        running.store.stop_wake(
            Some(running.project),
            running.wake.id,
            running.owner,
            running.wake.revision,
            WakeStopReason::SourceInterrupted,
            WakeFailure::Transient,
        ),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
    running.finish_source(RunState::Completed);
    assert!(
        running
            .store
            .stop_interrupted_chat_wake(&running.wake)
            .is_err()
    );

    let interrupted = Chat::new();
    interrupted.finish_source(RunState::Interrupted);
    let forged_target = |project, source_run, seat| {
        let mut forged = interrupted.wake.clone();
        forged.target = WakeTarget::ProjectChat {
            project,
            source_run,
            seat,
        };
        forged
    };
    let (project, source_run, owner) = (
        interrupted.project,
        interrupted.source_run,
        interrupted.owner,
    );
    let mut forged_decision = interrupted.wake.clone();
    forged_decision.decision = Some(DecisionId::new());
    for forged in [
        forged_target(project, RunId::new(), owner),
        forged_target(ProjectId::new(), source_run, owner),
        forged_target(project, source_run, SeatId::new()),
        forged_decision,
    ] {
        assert!(
            interrupted
                .store
                .stop_interrupted_chat_wake(&forged)
                .is_err()
        );
    }
    for chat in [running, interrupted] {
        assert_eq!(
            crate::pending_wakes(&chat.store, chat.project).unwrap(),
            vec![chat.wake]
        );
    }
}

#[test]
fn source_interrupted_project_chat_stop_is_revision_fenced_terminal_and_survives_reopen() {
    let mut chat = Chat::new();
    chat.finish_source(RunState::Interrupted);
    chat.defer(chat.wake.revision).unwrap();
    assert!(chat.store.stop_interrupted_chat_wake(&chat.wake).is_err());
    let current = crate::pending_wakes(&chat.store, chat.project).unwrap()[0].clone();
    assert_eq!(current.revision, chat.wake.revision + 1);
    chat.store.stop_interrupted_chat_wake(&current).unwrap();
    let (state, reason, revision, _) = chat.stored_wake();
    assert_eq!(state, "pending");
    assert_eq!(reason.as_deref(), Some("source_interrupted"));
    assert_eq!(revision, current.revision + 1);
    assert!(matches!(
        chat.defer(revision),
        Err(StoreError::Run(hull_store::RunErrorKind::WakeNotEligible))
    ));
    chat.assert_wake_refused(&chat.store);
    drop(chat.store);
    chat.store = open_store(&chat.directory);
    chat.assert_wake_refused(&chat.store);
    let record = decision_record(&chat.store, chat.project, chat.decision);
    assert_eq!(
        record.continuation_stop,
        Some(WakeStopReason::SourceInterrupted)
    );
}

#[test]
fn source_interrupted_project_chat_stop_accepts_failed_and_cancelled_sources() {
    for state in [RunState::Failed, RunState::Cancelled] {
        let chat = Chat::new();
        chat.finish_source(state);
        chat.store.stop_interrupted_chat_wake(&chat.wake).unwrap();
        let (state, reason, _, _) = chat.stored_wake();
        assert_eq!(state, "pending");
        assert_eq!(reason.as_deref(), Some("source_interrupted"));
    }
}
