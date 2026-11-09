use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, AwayIntervalId, AwayPolicy,
    AwayPolicyRevision, CommandId, ContentHash, EffectId, EventCursor, PresenceMode, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SetPresenceInput,
    SourceRevision, TaskId, ToolCallId,
};
use hull_store::{CreateWorkInput, Store, StoreError};
use tempfile::TempDir;

fn create_project(store: &Store, name: &str) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, name)
        .expect("public Store project creation succeeds");
    project
}

fn create_work(store: &Store, project: ProjectId, owner: SeatId) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Work during owner absence".to_owned(),
            outcome: "Durable event appears in briefing".to_owned(),
            done_condition: "Completion and evidence are committed".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .unwrap();
    (task, item)
}

fn create_seat(store: &Store, project: ProjectId, seat: SeatId) {
    store
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Away-period worker",
            "worker",
        )
        .expect("public Store seat creation succeeds");
}

fn start_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, QueueItemId, RunId, AttemptId, SeatId) {
    create_seat(store, project, owner);
    let (task, source_item) = create_work(store, project, owner);
    let run = RunId::new();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"pinned instructions"),
    );
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            owner,
            vec![source.clone()],
        ))
        .unwrap();
    let attempt = AttemptId::new();
    let route = AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "local-store-test".to_owned(),
        model: "no-provider-called".to_owned(),
        source_revision: source,
        credential_ref: None,
    };
    store.start_attempt(run, attempt, route, None).unwrap();
    (task, source_item, run, attempt, owner)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public Store scenario checks presence revisioning, interval continuity, and durability across reopen."
)]
fn public_store_presence_is_revisioned_and_durable() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("away.sqlite3");
    let store = Store::open(&database).unwrap();
    let initial = store.away_policy().unwrap();
    assert_eq!(initial, AwayPolicy::default());
    let interval = AwayIntervalId::new();
    let start = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::FIRST,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };

    store.set_presence(start).unwrap();
    assert_eq!(store.away_policy().unwrap().revision.get(), 2);
    assert_eq!(store.away_policy().unwrap().active_interval, Some(interval));

    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::PresenceNotAuthorized)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::RevisionConflict)
    ));

    let close = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::new(2).unwrap(),
        mode: PresenceMode::Present,
        interval: Some(interval),
    };
    store.set_presence(close).unwrap();
    assert_eq!(store.away_policy().unwrap().mode, PresenceMode::Present);
    assert_eq!(store.away_policy().unwrap().revision.get(), 3);
    let returned_interval = store.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(returned_interval.id, interval);
    let start_cursor = returned_interval.start_cursor;
    let end_cursor = returned_interval.ended.unwrap().end_cursor;
    assert!(start_cursor < end_cursor);
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
    let saved = reopened.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(saved.start_cursor, start_cursor);
    assert_eq!(saved.ended.unwrap().end_cursor, end_cursor);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One durable workflow test protects the atomic outcome, terminalization, and acceptance linkage across reopen."
)]
fn declared_work_outcome_closes_final_assignment_and_survives_acceptance_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("work-outcome.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, owner) = start_run(&store, project, owner);
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("evidence/result.txt").unwrap(),
        content_hash: ContentHash::sha256(b"recorded result"),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .attach_work_evidence(CommandId::new(), task, item, 1, owner, artifact.clone())
        .unwrap();

    let declaration = CommandId::new();
    let completion_effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            completion_effect,
            ToolCallId::new(),
            "project.complete_work",
            ContentHash::sha256(b"completion arguments"),
            owner,
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), completion_effect, owner)
        .unwrap();
    store
        .declare_work_completed(
            declaration,
            task,
            item,
            run,
            attempt,
            2,
            owner,
            "Implemented and verified the result".to_owned(),
            vec![artifact.clone()],
        )
        .unwrap();

    let declared = store.work_snapshot(project, task, 10).unwrap();
    let outcome = declared.completion.as_ref().unwrap();
    assert_eq!(outcome.revision, 3);
    assert_eq!(outcome.result, "Implemented and verified the result");
    assert_eq!(outcome.actor, Actor::Seat(owner));
    assert_eq!(outcome.source_item, item);
    assert_eq!(outcome.source_run, run);
    assert_eq!(outcome.source_attempt, attempt);
    assert_eq!(outcome.evidence, vec![artifact.clone()]);
    assert!(outcome.current);
    assert!(!outcome.accepted);
    assert_eq!(
        declared.obligations[0].state,
        hull_store::QueueItemState::Completed
    );

    assert!(matches!(
        store.transition_run(CommandId::new(), run, RunState::Completed, owner,),
        Err(StoreError::InvalidTransition)
    ));
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            owner,
        )
        .unwrap();
    let error = store
        .transition_run(CommandId::new(), run, RunState::Completed, owner)
        .expect_err("unsettled completion effect must prevent run terminalization");
    assert!(matches!(error, StoreError::InvalidTransition), "{error:?}");
    store
        .settle_effect(
            CommandId::new(),
            completion_effect,
            hull_core::ToolOutcome::Success { content: vec![] },
            owner,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Completed, owner)
        .unwrap();

    store
        .accept_work(CommandId::new(), task, Actor::User, 3, vec![artifact])
        .unwrap();
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let accepted = reopened.work_snapshot(project, task, 10).unwrap();
    let outcome = accepted.completion.as_ref().unwrap();
    assert_eq!(
        accepted.acceptance.as_ref().unwrap().outcome_revision,
        Some(3)
    );
    assert!(outcome.current);
    assert!(outcome.accepted);
}

#[path = "work_outcome_cancellation.rs"]
mod work_outcome_cancellation;
