#[path = "user_model/lifecycle.rs"]
mod lifecycle;
#[path = "user_model/privacy.rs"]
mod privacy;

use hull_core::{
    Actor, AttemptId, AttemptRouteSnapshot, AttemptState, BeliefUncertainty, CommandId,
    ConditionalBelief, ConditionalBeliefInput, ContentHash, DecisionHopState, DecisionOption,
    DecisionOptionId, DecisionRequest, DecisionResponseKind, DecisionUrgency, EventCursor,
    EvidenceCursor, EvidenceEpisode, EvidenceEpisodeId, EvidenceEpisodeInput, EvidenceTrust,
    LearningControls, ModelDimension, ModelRevision, ModelScope, ModelSource, ModelSourceId,
    ModelStateRevision, ProjectId, ProjectRelativePath, RunContext, RunId, RunState, Scope, SeatId,
    SourcePermissions, SourceRevision, SourceStatus, Timestamp, UserModelId, UserModelRevision,
    UserModelRevisionId, UserModelRevisionInput,
};
use hull_store::{
    AdvanceDecisionRouteInput, AdvanceUserBehaviorCursorInput, AnswerDecisionInput,
    CreateDecisionInput, RecordEvidenceInput, RegisterModelSourceInput, RemoveModelSourceInput,
    ReplaceUserModelInput, SetLearningControlsInput, Store, StoreError,
};
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    database: std::path::PathBuf,
    store: Store,
    scope: ModelScope,
    model: UserModelId,
    answer_command: CommandId,
    origin_event: hull_core::EventId,
    non_choice_event: hull_core::EventId,
}

#[allow(
    clippy::too_many_lines,
    reason = "The fixture builds the durable model, source, run, and authorization graph shared by acceptance scenarios."
)]
fn fixture() -> Fixture {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("user-model.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "M1 user model")
        .unwrap();
    let non_choice_event = store
        .events_after(project, EventCursor::new(0), 10)
        .unwrap()
        .events
        .into_iter()
        .next()
        .unwrap()
        .id;
    let requester = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            project,
            requester,
            "Evidence requester",
            "worker",
        )
        .unwrap();
    let decision = hull_core::DecisionId::new();
    let option = DecisionOptionId::new();
    let now = Timestamp::now();
    let request = DecisionRequest {
        id: decision,
        revision: hull_core::DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: hull_core::DecisionOrigin {
            task: None,
            obligation: None,
            requester,
        },
        route: vec![
            hull_core::DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            hull_core::DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: hull_core::DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: hull_core::DecisionQuestionKind::Choose,
        question: "Which preference should be recorded?".to_owned(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Prefer option A".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            owner: requester,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: hull_core::DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(requester),
            user_override_reason: None,
        })
        .unwrap();
    let answer_command = CommandId::new();
    store
        .answer_decision(AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                expected_revision: hull_core::DecisionRevision::new(2).unwrap(),
                command: answer_command,
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text("Option A".to_owned()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
    let origin_event = store
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .events
        .into_iter()
        .find(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::DecisionAnswered { ref answer, .. }
                    if answer.decision == decision
            )
        })
        .unwrap()
        .id;
    Fixture {
        directory,
        database,
        store,
        scope: ModelScope::Project(project),
        model: UserModelId::new(),
        answer_command,
        origin_event,
        non_choice_event,
    }
}

fn journal_head(store: &Store, project: ProjectId) -> EventCursor {
    store
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .next_cursor
}

fn source(fixture: &Fixture, id: ModelSourceId) -> ModelSource {
    ModelSource::new(
        id,
        fixture.scope.clone(),
        SourceRevision::new(
            ProjectRelativePath::new("notes/preferences.md").unwrap(),
            ContentHash::sha256(b"source bytes"),
        ),
        "parser-v1".to_owned(),
        SourcePermissions::new(true, true),
        SourceStatus::Active,
        Timestamp::now(),
    )
    .unwrap()
}

fn episode(fixture: &Fixture, source: &ModelSource, dedup_key: &str) -> EvidenceEpisode {
    episode_from_origin(fixture, source, dedup_key, fixture.origin_event)
}

fn episode_from_origin(
    fixture: &Fixture,
    source: &ModelSource,
    dedup_key: &str,
    origin_event: hull_core::EventId,
) -> EvidenceEpisode {
    episode_with_selection(fixture, source, dedup_key, origin_event, "Option A")
}

fn episode_with_selection(
    fixture: &Fixture,
    source: &ModelSource,
    dedup_key: &str,
    origin_event: hull_core::EventId,
    selection: &str,
) -> EvidenceEpisode {
    EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: source.id(),
        source_revision: source.revision().clone(),
        origin_event: Some(origin_event),
        dedup_key: dedup_key.to_owned(),
        scope: fixture.scope.clone(),
        actor: Actor::User,
        trust: EvidenceTrust::ExplicitUser,
        situation: "Choosing how to resolve a work item".to_owned(),
        options: vec!["Option A".to_owned(), "Option B".to_owned()],
        selection_or_correction: selection.to_owned(),
        rationale: Some("It is clearer".to_owned()),
        supersedes: None,
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap()
}

fn enable_learning(fixture: &Fixture) -> ModelStateRevision {
    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(0),
            controls: LearningControls::new(true, true),
        })
        .unwrap();
    ModelStateRevision::new(1)
}

fn register_source(
    fixture: &Fixture,
    source: &hull_core::ModelSource,
    expected_state: ModelStateRevision,
    before_answer: Option<CommandId>,
    reactivate_removed: bool,
) -> hull_store::CommitReceipt {
    fixture
        .store
        .register_model_source(RegisterModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            before_answer,
            reactivate_removed,
            source: source.clone(),
        })
        .unwrap()
}

#[test]
fn source_registration_starts_at_head_and_reenable_moves_learning_floor() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let initial_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    fixture
        .store
        .register_model_source(RegisterModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: initial_state,
            before_answer: None,
            reactivate_removed: false,
            source: source.clone(),
        })
        .unwrap();

    // The answer in this fixture predates registration, so its event is below the new floor.
    let registered = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(registered.checkpoint_cursor, registered.enable_cursor);
    assert!(registered.checkpoint_cursor.get() > 0);

    let next_event = fixture
        .store
        .create_seat(
            CommandId::new(),
            project,
            SeatId::new(),
            "Cursor advance",
            "worker",
        )
        .unwrap()
        .last_cursor
        .unwrap();
    let advanced = fixture
        .store
        .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
            project,
            model: fixture.model,
            source: source.id(),
            expected_checkpoint_revision: registered.checkpoint_revision,
            expected_control_revision: registered.control_revision,
            checkpoint_cursor: next_event,
        })
        .unwrap();
    assert_eq!(advanced.checkpoint_cursor, next_event);
    assert_eq!(
        advanced.checkpoint_revision,
        registered.checkpoint_revision + 1
    );

    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(2),
            controls: LearningControls::new(false, true),
        })
        .unwrap();
    let disabled_head = journal_head(&fixture.store, project);
    assert!(matches!(
        fixture
            .store
            .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
                project,
                model: fixture.model,
                source: source.id(),
                expected_checkpoint_revision: advanced.checkpoint_revision,
                expected_control_revision: advanced.control_revision,
                checkpoint_cursor: next_event,
            }),
        Err(StoreError::RevisionConflict)
    ));

    fixture
        .store
        .set_learning_controls(SetLearningControlsInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state: ModelStateRevision::new(3),
            controls: LearningControls::new(true, true),
        })
        .unwrap();
    let reenabled = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(reenabled.enable_cursor, disabled_head);
    assert_eq!(reenabled.checkpoint_cursor, disabled_head);
    assert_eq!(reenabled.control_revision, advanced.control_revision + 2);
}

#[test]
fn retry_of_committed_answer_does_not_reactivate_removed_learning_source() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let mut expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    let late_registration = register_source(
        &fixture,
        &source,
        expected_state,
        Some(fixture.answer_command),
        false,
    );
    assert!(late_registration.first_cursor.is_none());
    assert!(matches!(
        fixture
            .store
            .user_behavior_cursor(project, fixture.model, source.id()),
        Err(StoreError::UserBehaviorCursorMissing)
    ));

    register_source(&fixture, &source, expected_state, None, false);
    expected_state = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap()
        .state_revision;
    let original_cursor = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    fixture
        .store
        .remove_model_source(RemoveModelSourceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source: source.id(),
        })
        .unwrap();

    let retry = register_source(
        &fixture,
        &source,
        expected_state,
        Some(fixture.answer_command),
        true,
    );
    assert!(retry.first_cursor.is_none());
    assert!(retry.last_cursor.is_none());
    assert!(matches!(
        fixture
            .store
            .user_behavior_cursor(project, fixture.model, source.id()),
        Err(StoreError::UserBehaviorCursorMissing)
    ));

    let expected_state = fixture
        .store
        .user_model_snapshot(fixture.model, fixture.scope.clone())
        .unwrap()
        .state_revision;
    let head_before_reactivation = journal_head(&fixture.store, project);
    register_source(&fixture, &source, expected_state, None, true);
    let cursor = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    let project_head = journal_head(&fixture.store, project);
    assert_eq!(cursor.enable_cursor, head_before_reactivation);
    assert_eq!(cursor.checkpoint_cursor, head_before_reactivation);
    assert!(project_head > head_before_reactivation);
    assert!(cursor.control_revision > original_cursor.control_revision);
    assert!(matches!(
        fixture
            .store
            .advance_user_behavior_cursor(AdvanceUserBehaviorCursorInput {
                project,
                model: fixture.model,
                source: source.id(),
                expected_checkpoint_revision: original_cursor.checkpoint_revision,
                expected_control_revision: original_cursor.control_revision,
                checkpoint_cursor: cursor.checkpoint_cursor,
            }),
        Err(StoreError::RevisionConflict)
    ));
}

#[test]
fn user_behavior_cursor_and_unknown_dispatch_survive_store_reopen() {
    let fixture = fixture();
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture is project-scoped"),
    };
    let expected_state = enable_learning(&fixture);
    let source = source(&fixture, ModelSourceId::new());
    register_source(&fixture, &source, expected_state, None, false);
    let cursor_before = fixture
        .store
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    assert_eq!(cursor_before.checkpoint_cursor, cursor_before.enable_cursor);
    assert!(cursor_before.enable_cursor.get() > 0);
    let (run, attempt) = completed_generation(&fixture);
    let database = fixture.database.clone();
    drop(fixture.store);

    let reopened = Store::open(&database).unwrap();
    let cursor_after = reopened
        .user_behavior_cursor(project, fixture.model, source.id())
        .unwrap();
    drop(reopened);

    let connection = rusqlite::Connection::open(&database).unwrap();
    let certainty_is_unknown: bool = connection
        .query_row(
            "SELECT provider_dispatch_certainty IS NULL FROM attempts
             WHERE run_id=?1 AND attempt_id=?2",
            rusqlite::params![run.to_string(), attempt.to_string()],
            |row| row.get(0),
        )
        .unwrap();

    assert_eq!(cursor_after, cursor_before);
    assert!(certainty_is_unknown);
}

fn record(
    fixture: &Fixture,
    expected_state: ModelStateRevision,
    source: ModelSource,
    episode: EvidenceEpisode,
    command_id: CommandId,
) -> hull_store::CommitReceipt {
    fixture
        .store
        .record_evidence(RecordEvidenceInput {
            command_id,
            actor: Actor::User,
            model: fixture.model,
            scope: fixture.scope.clone(),
            expected_state,
            source,
            episode,
        })
        .unwrap()
}

fn completed_generation(fixture: &Fixture) -> (RunId, AttemptId) {
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture uses a project scope"),
    };
    let seat = SeatId::new();
    fixture
        .store
        .create_seat(CommandId::new(), project, seat, "M1 generator", "worker")
        .unwrap();
    completed_generation_for_seat(fixture, seat)
}

#[allow(
    clippy::too_many_lines,
    reason = "One fixture helper constructs a completed generation with its persisted attempt and evidence."
)]
fn completed_generation_for_seat(fixture: &Fixture, seat: SeatId) -> (RunId, AttemptId) {
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture uses a project scope"),
    };
    let task = hull_core::TaskId::new();
    fixture
        .store
        .create_task(
            CommandId::new(),
            project,
            task,
            "M1 model generation",
            hull_core::QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("generation/instructions.md").unwrap(),
        ContentHash::sha256(b"generation instructions"),
    );
    fixture
        .store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source_revision.clone()],
        ))
        .unwrap();
    let attempt = AttemptId::new();
    fixture
        .store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".to_owned(),
                route: "m1-test".to_owned(),
                model: "fixture-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    fixture
        .store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            seat,
        )
        .unwrap();
    fixture
        .store
        .transition_run(CommandId::new(), run, RunState::Completed, seat)
        .unwrap();
    (run, attempt)
}

fn completed_attempt_event_for_seat(fixture: &Fixture, seat: SeatId) -> hull_core::EventId {
    let project = match &fixture.scope {
        ModelScope::Project(project) => *project,
        ModelScope::OwnerGlobal => unreachable!("fixture uses a project scope"),
    };
    let (run, attempt) = completed_generation_for_seat(fixture, seat);
    fixture
        .store
        .events_after(project, EventCursor::new(0), 100)
        .unwrap()
        .events
        .into_iter()
        .find(|event| {
            event.actor == Actor::Seat(seat)
                && matches!(
                    &event.event,
                    hull_core::DomainEvent::AttemptTransitioned {
                        run: event_run,
                        attempt: event_attempt,
                        state: AttemptState::Completed,
                        ..
                    } if *event_run == run && *event_attempt == attempt
                )
        })
        .expect("completed seat attempt event is persisted")
        .id
}

fn revision(
    fixture: &Fixture,
    evidence: EvidenceEpisodeId,
    evidence_cursor: u64,
    generation: (RunId, AttemptId),
    revision_number: u64,
    previous: Option<UserModelRevisionId>,
    expected_state: ModelStateRevision,
) -> UserModelRevision {
    let dimensions = [
        ModelDimension::Priorities,
        ModelDimension::Tradeoffs,
        ModelDimension::Risk,
        ModelDimension::Taste,
        ModelDimension::Communication,
    ];
    let beliefs = dimensions
        .into_iter()
        .map(|dimension| {
            ConditionalBelief::new(ConditionalBeliefInput {
                dimension,
                condition: "when choices are comparable".to_owned(),
                belief: "prefers a clear tradeoff".to_owned(),
                supporting: vec![evidence],
                counterexamples: Vec::new(),
                uncertainty: BeliefUncertainty::Supported,
            })
            .unwrap()
        })
        .collect();
    UserModelRevision::new(UserModelRevisionInput {
        model: fixture.model,
        id: UserModelRevisionId::new(),
        revision: ModelRevision::new(revision_number).unwrap(),
        previous,
        scope: fixture.scope.clone(),
        expected_state,
        evidence_cursor: EvidenceCursor::new(evidence_cursor),
        policy_revision: 1,
        beliefs,
        insufficient_dimensions: Vec::new(),
        generation_run: generation.0,
        generation_attempt: generation.1,
        schema_version: 1,
        counting_revision: 1,
        committed_at: Timestamp::now(),
    })
    .unwrap()
}

fn seat_episode(
    fixture: &Fixture,
    source: &ModelSource,
    actor: Actor,
    origin_event: hull_core::EventId,
) -> EvidenceEpisode {
    EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: source.id(),
        source_revision: source.revision().clone(),
        origin_event: Some(origin_event),
        dedup_key: "seat-evidence".to_owned(),
        scope: fixture.scope.clone(),
        actor,
        trust: EvidenceTrust::AgentInference,
        situation: "A worker observed a repeated preference".to_owned(),
        options: vec!["A".to_owned(), "B".to_owned()],
        selection_or_correction: "A".to_owned(),
        rationale: None,
        supersedes: None,
        occurred_at: None,
        recorded_at: Timestamp::now(),
    })
    .unwrap()
}
