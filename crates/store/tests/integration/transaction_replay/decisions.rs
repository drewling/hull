use super::*;
use crate::{
    append_success, ask_user, create_work, decision_record, decision_request, go_away,
    later_attempt, manual_answer, new_run, pending_message, sql, start_work,
};
use hull_core::{
    Actor, AttemptId, DecisionId, DecisionRequest, DecisionScope, DecisionSource, ProjectId, RunId,
    RunState, RunTarget, Scope, SeatId, ToolCallId,
};
use hull_store::{CreateDecisionForRunInput, Store, StoreError};
use tempfile::TempDir;

/// A live run and the question it is about to ask.
struct Asking {
    directory: TempDir,
    store: Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    run: RunId,
    request: DecisionRequest,
    source: DecisionSource,
}

impl Asking {
    fn new() -> Self {
        let (directory, store, project, owner) = team();
        let (task, run) = start_work(&store, project, owner);
        let scope = DecisionScope::Project(Scope::of_project(project));
        let request = decision_request(scope, owner, Some(task));
        let source = ask_user(&store, run, request.id);
        Self {
            directory,
            store,
            project,
            owner,
            task,
            run,
            request,
            source,
        }
    }

    fn input(&self) -> CreateDecisionForRunInput {
        CreateDecisionForRunInput {
            source: self.source,
            actor: Actor::Seat(self.owner),
            owner: self.owner,
            request: self.request.clone(),
            about_seat: None,
        }
    }

    fn asked() -> Self {
        let asking = Self::new();
        asking
            .store
            .create_decision_for_run(asking.input())
            .unwrap();
        asking
    }

    fn save_result(&self) {
        append_success(
            &self.store,
            self.run,
            ToolCallId::from_uuid(self.request.id.as_uuid()),
        );
    }

    fn complete_hook(&self, store: &Store) -> Result<bool, StoreError> {
        store.complete_away_triage_hook(Some(self.project), self.request.id, self.source)
    }

    fn missing(&self, decision: DecisionId) -> bool {
        let scope = hull_store::DecisionReadScope::new(
            std::slice::from_ref(&self.project),
            false,
            Some(self.project),
        );
        matches!(
            self.store.get_decision(scope, decision),
            Err(StoreError::Decision(
                hull_store::DecisionErrorKind::NotFound
            ))
        )
    }
}

#[test]
fn interrupted_source_after_result_does_not_become_ready_on_reopen() {
    let asking = Asking::asked();
    asking.save_result();
    go_away(&asking.store);
    let Asking {
        directory,
        store,
        project,
        run,
        request,
        source,
        ..
    } = asking;
    drop(store);
    let reopened = open_store(&directory);
    let record = decision_record(&reopened, project, request.id);
    assert_eq!(record.snapshot.away_triage, None);
    assert!(reopened.next_away_triage().unwrap().is_none());
    assert!(
        reopened
            .complete_away_triage_hook(Some(project), request.id, source)
            .is_err()
    );
    let state = reopened
        .run_record(Some(project), run)
        .unwrap()
        .unwrap()
        .state;
    assert_eq!(state, RunState::Interrupted);
    assert!(reopened.pending_messages(None).unwrap().is_empty());
}

#[test]
fn a_late_hook_never_promotes_an_answered_or_cancelled_question() {
    for answered in [true, false] {
        let asking = Asking::asked();
        asking.save_result();
        let store = &asking.store;
        if answered {
            let option = asking.request.response_options[0].id;
            let answer = manual_answer(asking.request.id, option);
            store.answer_decision(answer).unwrap();
            assert!(!asking.complete_hook(store).unwrap());
        } else {
            store
                .finish_run(asking.run, RunState::Cancelled, asking.owner, None)
                .unwrap();
            assert!(asking.complete_hook(store).is_err());
            let record = decision_record(store, asking.project, asking.request.id);
            assert_eq!(record.snapshot.away_triage, None);
        }
        assert!(store.pending_messages(None).unwrap().is_empty());
    }
}

#[test]
fn away_claim_waits_for_the_exact_successful_question_and_hook_completion() {
    let asking = Asking::asked();
    let store = &asking.store;
    go_away(store);
    let hull = store.hull_seat_id();
    let pending = pending_message(hull, hull, "Review the question");
    let claim = || hull_store::AwayTriageClaim {
        project: Some(asking.project),
        decision: asking.request.id,
        message: pending.clone(),
        expected_revision: hull_core::DecisionRevision::FIRST,
    };
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(asking.complete_hook(store).is_err());
    asking.save_result();
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(store.next_away_triage().unwrap().is_none());
    assert!(asking.complete_hook(store).unwrap());
    assert_eq!(store.claim_away_triage(claim()).unwrap(), Some(pending.id));
    assert_eq!(store.claim_away_triage(claim()).unwrap(), None);
    assert!(!asking.complete_hook(store).unwrap());
    assert_eq!(store.pending_messages(None).unwrap().len(), 1);
}

#[test]
fn run_question_is_written_once_and_blocks_new_admission() {
    let asking = Asking::new();
    let (store, project, task) = (&asking.store, asking.project, asking.task);
    let connection = sql(&asking.directory);
    connection
        .execute_batch(
            "CREATE TRIGGER reject_decision_activity BEFORE INSERT ON activity
             WHEN NEW.kind='decision_opened'
             BEGIN SELECT RAISE(ABORT, 'injected decision activity failure'); END;",
        )
        .unwrap();
    let unblocked = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.create_decision_for_run(asking.input()),
        Err(StoreError::Persistence(
            hull_store::PersistenceError::Sqlite(_)
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), unblocked);
    assert!(asking.missing(asking.request.id));
    connection
        .execute_batch("DROP TRIGGER reject_decision_activity")
        .unwrap();
    store.create_decision_for_run(asking.input()).unwrap();

    let before = store.work_snapshot(project, task, 10).unwrap();
    let history = || {
        store
            .decision_history_page(
                &[project],
                false,
                Some(project),
                asking.request.id,
                None,
                20,
            )
            .unwrap()
            .items
    };
    let opened = history();
    assert_eq!(
        before.blocked_reason,
        Some(format!(
            "Waiting for an answer to decision {}",
            asking.request.id
        ))
    );
    assert!(matches!(
        store.create_decision_for_run(asking.input()),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    let next = new_run(RunTarget::Project { project, task }, asking.owner);
    assert!(matches!(
        store.begin_run(&next),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert!(matches!(
        store.admit_generate(&next, hull_store::GenerateAdmissionOptions::default()),
        Err(StoreError::Work(hull_store::WorkErrorKind::Blocked))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(history(), opened);
}

#[test]
fn briefing_keeps_pre_interval_waiting_in_the_interval_snapshot() {
    let asking = Asking::asked();
    let (store, project, task) = (&asking.store, asking.project, asking.task);
    let decision = asking.request.id;
    let interval = go_away(store);
    let input = hull_core::AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let briefing = store
        .away_briefing_page(hull_core::AwayBriefingPageInput {
            briefing: input.clone(),
            cursor: None,
        })
        .unwrap();
    assert_eq!(briefing.items.len(), 1);
    let waiting = &briefing.items[0];
    assert_eq!(waiting.task, Some(task));
    assert_eq!(waiting.decision, Some(decision));
    assert_eq!(
        waiting.summary.as_deref(),
        Some(asking.request.question.as_str())
    );
    let option = asking.request.response_options[0].id;
    store
        .answer_decision(manual_answer(decision, option))
        .unwrap();
    let after_unblock = store
        .away_briefing_page(hull_core::AwayBriefingPageInput {
            briefing: input,
            cursor: None,
        })
        .unwrap();
    assert!(
        after_unblock
            .items
            .iter()
            .all(|item| item.kind != hull_core::BriefingKind::Waiting)
    );
    assert_eq!(crate::queued_answers(store, Some(project)).len(), 1);
}

#[test]
fn live_ask_user_can_be_created_when_cancelled_work_has_no_source_task() {
    let (directory, store, project, owner) = team();
    let task = TaskId::new();
    store
        .create_task(project, task, "Cancelled ad-hoc task", owner)
        .unwrap();
    drop(store);
    let cancelled = sql(&directory).execute(
        "UPDATE tasks SET state='cancelled' WHERE id=?1",
        [task.to_string()],
    );
    assert_eq!(cancelled.unwrap(), 1);
    let store = open_store(&directory);
    let run = new_run(RunTarget::Project { project, task }, owner);
    store.begin_run(&run).unwrap();
    let scope = DecisionScope::Project(Scope::of_project(project));
    let request = decision_request(scope, owner, None);
    store
        .create_decision_for_run(CreateDecisionForRunInput {
            source: ask_user(&store, run.id, request.id),
            actor: Actor::Seat(owner),
            owner,
            request: request.clone(),
            about_seat: None,
        })
        .unwrap();

    let record = store.run_record(Some(project), run.id).unwrap().unwrap();
    assert_eq!(record.source_task_id, None);
    let saved = decision_record(&store, project, request.id);
    assert_eq!(saved.snapshot.request.origin.task, None);
}

#[test]
fn forged_tool_call_or_unrelated_work_origin_is_rejected_without_writing() {
    let asking = Asking::new();
    let DecisionSource::ToolCall {
        run,
        assistant_message,
        ..
    } = asking.source
    else {
        panic!("fixture must record an assistant tool call");
    };
    let forged_call = DecisionSource::ToolCall {
        run,
        attempt: AttemptId::FIRST,
        assistant_message,
        call: ToolCallId::new(),
    };
    let forged_attempt = later_attempt(asking.source);
    let mut unrelated = asking.input();
    unrelated.request.origin.task = Some(create_work(&asking.store, asking.project, asking.owner));
    for input in [
        CreateDecisionForRunInput {
            source: forged_call,
            ..asking.input()
        },
        CreateDecisionForRunInput {
            source: forged_attempt,
            ..asking.input()
        },
        unrelated,
    ] {
        assert!(matches!(
            asking.store.create_decision_for_run(input),
            Err(StoreError::Decision(
                hull_store::DecisionErrorKind::InvalidState
            ))
        ));
    }
    assert!(asking.missing(asking.request.id));
}

#[test]
fn away_shows_one_linked_question_until_answered_or_withdrawn() {
    for answer in [false, true] {
        let asking = Asking::asked();
        asking.save_result();
        let store = &asking.store;
        let id = asking.request.id;
        for visit in 0..3 {
            let interval = go_away(store);
            store
                .set_presence(hull_core::SetPresenceInput {
                    actor: Actor::User,
                    expected_revision: store.away_policy().unwrap().revision,
                    mode: hull_core::PresenceMode::Present,
                    interval: Some(interval),
                })
                .unwrap();
            let page = store.local_user_away_briefing_page(interval, None).unwrap();
            let links: Vec<_> = page
                .items
                .iter()
                .filter(|item| item.task == Some(asking.task))
                .map(|item| item.decision)
                .collect();
            if visit < 2 {
                assert_eq!(links, [Some(id)]);
            } else {
                assert!(links.is_empty());
            }
            if visit == 1 {
                if answer {
                    store
                        .answer_decision(manual_answer(id, asking.request.response_options[0].id))
                        .unwrap();
                } else {
                    store
                        .withdraw_decision(
                            id,
                            asking.owner,
                            Some(asking.project),
                            "Settled elsewhere",
                        )
                        .unwrap();
                }
            }
        }
    }
}
