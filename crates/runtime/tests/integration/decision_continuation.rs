use hull_core::CreateWorkInput;
use hull_core::{
    Actor, BlockedWorkContext, CommandId, DecisionHopState, DecisionId, DecisionOption,
    DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, ProjectId, ReviewLink,
    Scope, SeatId, TaskId, Timestamp,
};
use hull_runtime::{DecisionReadContext, Runtime, RuntimeError};
use hull_store::{AdvanceDecisionRouteInput, CreateDecisionInput, Store, StoreError};
use tempfile::TempDir;

fn create_project_and_seat_at_root(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    root: std::path::PathBuf,
) {
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(
            project,
            "W3b decision acceptance",
            &root.canonicalize().unwrap(),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
}

fn create_work(store: &Store, project: ProjectId, seat: SeatId) -> (TaskId, TaskId, SeatId) {
    let task = TaskId::new();
    let item = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "W3b blocked obligation".into(),
            outcome: "The routed decision is answered".into(),
            done_condition: "The obligation can continue".into(),
            owner: seat,
        })
        .unwrap();
    (task, item, seat)
}

fn decision_request(
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
    created_at: Timestamp,
) -> DecisionRequest {
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap()),
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            requester,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: created_at,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: created_at,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which safe option should be used?".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Keep current route".into(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

async fn create_and_route_to_user(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    created_at: Timestamp,
) -> (DecisionRequest, SeatId) {
    create_and_route_to_user_with_review_links(store, project, requester, created_at, Vec::new())
        .await
}

async fn create_and_route_to_user_with_review_links(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    created_at: Timestamp,
    review_links: Vec<ReviewLink>,
) -> (DecisionRequest, SeatId) {
    let (task, _, owner) = create_work(store, project, requester);
    let mut request = decision_request(project, requester, task, created_at);
    request.evidence = review_links
        .iter()
        .filter_map(|link| match link {
            ReviewLink::Artifact { target, .. } => Some(target.clone()),
            _ => None,
        })
        .collect();
    request.review_links = review_links;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: request.clone(),
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: request.id,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    (request, owner)
}

#[tokio::test]
async fn handling_count_is_exact_beyond_the_first_bounded_page() {
    use hull_runtime::DecisionInboxFilter;

    let root = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    create_project_and_seat_at_root(&store, project, seat, root.path().to_owned());
    for _ in 0..101 {
        let mut request = decision_request(project, seat, TaskId::new(), Timestamp::now());
        request.origin.task = None;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(seat),
                owner: seat,
                request,
            })
            .unwrap();
    }
    drop(store);
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let (count, first) = runtime.decision_handling_inbox(&context, 0).await.unwrap();
    assert_eq!(count, 101);
    assert_eq!(first.decisions.len(), 100);
    let cursor = first.next_after_id.expect("first page has more");
    let next = runtime
        .decision_inbox_page(
            &context,
            DecisionInboxFilter::InProgressElsewhere,
            Some(cursor),
            100,
        )
        .await
        .unwrap();
    assert_eq!(next.decisions.len(), 1);
    assert!(next.next_after_id.is_none());
    let (count, retained) = runtime
        .decision_handling_inbox(&context, 101)
        .await
        .unwrap();
    assert_eq!(count, 101);
    assert_eq!(retained.decisions.len(), 101);
    assert!(retained.next_after_id.is_none());
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn user_can_answer_current_question_after_it_routes_to_them() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (request, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let mut wrong_holder = manual_answer(&request);
    wrong_holder.answer.actor = Actor::Seat(requester);
    wrong_holder.owner = Some(requester);
    assert_eq!(
        runtime
            .answer_decision(wrong_holder)
            .await
            .unwrap_err()
            .answer_rejection(),
        Some(hull_runtime::AnswerRejection::NotAuthorized)
    );
    runtime
        .answer_decision(manual_answer(&request))
        .await
        .unwrap();
}

#[tokio::test]
async fn user_cannot_answer_or_retry_project_seat_held_question() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (task, _, owner) = create_work(&store, project, requester);
    let project_request = decision_request(project, requester, task, Timestamp::now());
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: project_request.clone(),
        })
        .unwrap();
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let error = runtime
        .answer_decision(manual_answer(&project_request))
        .await
        .unwrap_err();
    assert_eq!(
        error.answer_rejection(),
        Some(hull_runtime::AnswerRejection::NotAuthorized)
    );
    let context = DecisionReadContext::for_local_user_including_host(vec![project]);
    let retry = |request: &DecisionRequest| hull_core::AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: request.revision,
        expected: hull_core::AwayTriageExpectation::Unattributed,
    };
    assert!(
        runtime
            .retry_away_triage(
                &context,
                Some(project),
                project_request.id,
                retry(&project_request)
            )
            .await
            .is_err()
    );
    let project_record = runtime
        .get_decision(&context, project, project_request.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(project_record.snapshot.request.state, DecisionState::Open);
}

#[tokio::test]
async fn user_can_answer_host_seat_held_question_but_cannot_retry_it() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let hull = store.hull_seat_id();
    let mut host_request =
        decision_request(ProjectId::new(), hull, TaskId::new(), Timestamp::now());
    host_request.scope = hull_core::DecisionScope::Host;
    host_request.origin.task = None;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(hull),
            owner: hull,
            request: host_request.clone(),
        })
        .unwrap();
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    assert!(
        runtime
            .retry_away_triage(
                &context,
                None,
                host_request.id,
                hull_core::AwayTriageRetry {
                    command: CommandId::new(),
                    expected_revision: host_request.revision,
                    expected: hull_core::AwayTriageExpectation::Unattributed,
                }
            )
            .await
            .is_err()
    );
    runtime
        .answer_decision(manual_answer(&host_request))
        .await
        .unwrap();
    let host = runtime
        .get_decision(&context, None, host_request.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(host.snapshot.request.state, DecisionState::Answered);
}

#[test]
fn answer_rejection_distinguishes_decision_payload_from_state_and_wrapped_failures() {
    use hull_runtime::AnswerRejection;
    use hull_store::DecisionErrorKind::{
        BlockerChanged, InvalidPayload, InvalidState, NotAuthorized, NotFound,
    };

    for (kind, expected) in [
        (NotFound, Some(AnswerRejection::QuestionUnavailable)),
        (NotAuthorized, Some(AnswerRejection::NotAuthorized)),
        (BlockerChanged, Some(AnswerRejection::BlockerChanged)),
        (InvalidPayload, Some(AnswerRejection::InvalidAnswer)),
        (InvalidState, None),
    ] {
        assert_eq!(
            RuntimeError::from(StoreError::Decision(kind)).answer_rejection(),
            expected
        );
        let wrapped = StoreError::caused(
            StoreError::Decision(kind),
            std::io::Error::other("wrapped store failure"),
        );
        let wrapped_expected = if kind == InvalidPayload {
            expected
        } else {
            None
        };
        assert_eq!(
            RuntimeError::from(wrapped).answer_rejection(),
            wrapped_expected
        );
    }
    for error in [
        StoreError::Command(hull_store::CommandErrorKind::RevisionConflict),
        StoreError::Command(hull_store::CommandErrorKind::PayloadConflict),
        StoreError::Persistence(hull_store::PersistenceError::Poisoned),
    ] {
        let wrapped = StoreError::caused(error, std::io::Error::other("wrapped store failure"));
        assert_eq!(RuntimeError::from(wrapped).answer_rejection(), None);
    }
    assert_eq!(RuntimeError::ShuttingDown.answer_rejection(), None);
    assert_eq!(RuntimeError::StoreWorkerFailed.answer_rejection(), None);
}

#[tokio::test]
async fn answer_rejections_distinguish_definitive_failures_from_unknown_retries() {
    use hull_runtime::AnswerRejection;

    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (request, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let mut input = manual_answer(&request);
    input.answer.selected_option = DecisionOptionId::new();
    let invalid = runtime.answer_decision(input.clone()).await.unwrap_err();
    assert_eq!(
        invalid.answer_rejection(),
        Some(AnswerRejection::InvalidAnswer)
    );
    input.answer.decision = DecisionId::new();
    let missing = runtime.answer_decision(input.clone()).await.unwrap_err();
    assert_eq!(
        missing.answer_rejection(),
        Some(AnswerRejection::QuestionUnavailable)
    );
    input.answer.decision = request.id;
    input.answer.selected_option = request.response_options[0].id;
    runtime.answer_decision(input.clone()).await.unwrap();
    runtime.answer_decision(input.clone()).await.unwrap();
    let mut competing = input.clone();
    competing.answer.command = CommandId::new();
    assert_eq!(
        runtime
            .answer_decision(competing)
            .await
            .unwrap_err()
            .answer_rejection(),
        Some(AnswerRejection::QuestionChanged)
    );
    input.answer.note = Some("different payload".into());
    let conflict = runtime.answer_decision(input).await.unwrap_err();
    assert_eq!(
        conflict.answer_rejection(),
        None,
        "ambiguous command conflicts retain the command"
    );
}

#[tokio::test]
async fn competing_answers_commit_once_and_the_winner_retries_exactly() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (request, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let first = manual_answer(&request);
    let second = manual_answer(&request);
    let (first_result, second_result) = tokio::join!(
        runtime.answer_decision(first.clone()),
        runtime.answer_decision(second.clone()),
    );
    let (winner, rejection) = match (first_result, second_result) {
        (Ok(()), Err(error)) => (first, error),
        (Err(error), Ok(())) => (second, error),
        _ => panic!("exactly one competing answer must commit"),
    };
    assert_eq!(
        rejection.answer_rejection(),
        Some(hull_runtime::AnswerRejection::QuestionChanged)
    );
    let profile = runtime.user_profile().await.unwrap();
    assert_eq!(profile.evidence.len(), 1);
    runtime.answer_decision(winner.clone()).await.unwrap();
    assert_eq!(runtime.user_profile().await.unwrap(), profile);
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(runtime);

    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    runtime.answer_decision(winner.clone()).await.unwrap();
    assert_eq!(runtime.user_profile().await.unwrap(), profile);
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let record = runtime
        .get_decision(&context, project, request.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.answer, Some(winner.answer));
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn retry_reads_previous_answer_revision_without_rewriting_the_receipt() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (request, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let input = manual_answer(&request);
    runtime.answer_decision(input.clone()).await.unwrap();
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection.execute(
        "UPDATE decisions SET answer_command_json=json_set(answer_command_json, '$.answer.expected_revision', 2) WHERE decision_id=?1",
        [request.id.to_string()],
    ).unwrap();
    let before: String = connection
        .query_row(
            "SELECT answer_command_json FROM decisions WHERE decision_id=?1",
            [request.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    runtime.answer_decision(input).await.unwrap();
    let after: String = connection
        .query_row(
            "SELECT answer_command_json FROM decisions WHERE decision_id=?1",
            [request.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after, before);
}

#[test]
fn wrapped_invalid_answer_keeps_generic_store_diagnostic() {
    let error = RuntimeError::from(StoreError::caused(
        StoreError::Decision(hull_store::DecisionErrorKind::InvalidPayload),
        std::io::Error::other("sensitive-path-sentinel"),
    ));
    assert_eq!(
        error.answer_rejection(),
        Some(hull_runtime::AnswerRejection::InvalidAnswer)
    );
    assert_eq!(
        error.store_error_kind(),
        Some(hull_runtime::RuntimeStoreErrorKind::Other)
    );
}

#[tokio::test]
async fn inbox_filters_show_waiting_routed_and_answered_decisions() {
    use hull_core::DecisionInboxFilter;

    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (task, _, owner) = create_work(&store, project, requester);
    let in_progress = decision_request(project, requester, task, Timestamp::now());
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: in_progress.clone(),
        })
        .unwrap();
    let (waiting, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_inbox_filter(
        &runtime,
        &context,
        DecisionInboxFilter::WaitingOnYou,
        waiting.id,
    )
    .await;
    assert_inbox_filter(
        &runtime,
        &context,
        DecisionInboxFilter::InProgressElsewhere,
        in_progress.id,
    )
    .await;
    runtime
        .answer_decision(manual_answer(&waiting))
        .await
        .unwrap();
    assert_inbox_filter(
        &runtime,
        &context,
        DecisionInboxFilter::Answered,
        waiting.id,
    )
    .await;
}

fn manual_answer(request: &DecisionRequest) -> hull_runtime::AnswerDecisionInput {
    hull_runtime::AnswerDecisionInput {
        answer: hull_core::DecisionAnswer {
            decision: request.id,
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: request.response_options[0].id,
            payload: hull_core::DecisionResponsePayload::Choose {
                value: hull_core::DecisionValue::Text("Yes".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    }
}

async fn assert_inbox_filter(
    runtime: &Runtime,
    context: &DecisionReadContext,
    filter: hull_core::DecisionInboxFilter,
    expected: DecisionId,
) {
    let page = runtime
        .decision_inbox_page(context, filter, None, 10)
        .await
        .unwrap();
    assert_eq!(
        page.decisions
            .iter()
            .map(|item| item.request.id)
            .collect::<Vec<_>>(),
        vec![expected],
        "filter {filter:?}"
    );
}

#[tokio::test]
async fn inbox_rejects_invalid_page_limits_and_cursors() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    create_project_and_seat_at_root(
        &store,
        project,
        SeatId::new(),
        directory.path().join("project"),
    );
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let filter = hull_core::DecisionInboxFilter::WaitingOnYou;
    assert!(matches!(
        runtime.decision_inbox_page(&context, filter, None, 0).await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::LimitExceeded
    ));
    assert!(matches!(
        runtime
            .decision_inbox_page(&context, filter, Some(DecisionId::new()), 10)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
}

#[tokio::test]
async fn runtime_decision_reads_bind_project_context_and_page_by_id() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let requester = SeatId::new();
    let other_requester = SeatId::new();
    let project_root = directory.path().join("project");
    let other_project_root = directory.path().join("other-project");
    create_project_and_seat_at_root(&store, project, requester, project_root);
    create_project_and_seat_at_root(&store, other_project, other_requester, other_project_root);

    let at = |seconds: i64| {
        Timestamp::from_utc(jiff::Timestamp::constant(1_800_000_000 + seconds, 0)).unwrap()
    };
    let first_time = at(0);
    let (first, _) = Box::pin(create_and_route_to_user(
        &store, project, requester, first_time,
    ))
    .await;
    let second_time = at(1);
    let (second, _) = Box::pin(create_and_route_to_user(
        &store,
        project,
        requester,
        second_time,
    ))
    .await;
    let other_time = at(2);
    let (foreign, _) = Box::pin(create_and_route_to_user(
        &store,
        other_project,
        other_requester,
        other_time,
    ))
    .await;

    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let context = DecisionReadContext::for_local_user(vec![project, project]).unwrap();
    let first_page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            1,
        )
        .await
        .unwrap();
    assert_eq!(first_page.decisions.len(), 1);
    assert_eq!(first_page.decisions[0].request.id, first.id);
    let after_id = first_page
        .next_after_id
        .expect("second authorized decision has a next page");

    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(runtime);
    let store = Store::open(&database).unwrap();
    let third_time = at(3);
    let (third, _) = Box::pin(create_and_route_to_user(
        &store, project, requester, third_time,
    ))
    .await;
    drop(store);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let second_page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            Some(after_id),
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        second_page
            .decisions
            .iter()
            .map(|snapshot| snapshot.request.id)
            .collect::<Vec<_>>(),
        vec![second.id, third.id]
    );
    assert!(
        !second_page
            .decisions
            .iter()
            .any(|snapshot| snapshot.request.id == foreign.id)
    );

    assert!(matches!(
        runtime
            .decision_history_page(&context, other_project, foreign.id, None)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::DecisionNotFound
    ));
}

fn seed_authorized_projects(directory: &TempDir, database: &std::path::Path) -> Vec<ProjectId> {
    let mut projects = Vec::new();
    let mut connection = rusqlite::Connection::open(database).unwrap();
    let transaction = connection.transaction().unwrap();
    {
        let mut insert = transaction
            .prepare("INSERT INTO projects(id,name,created_at,root) VALUES(?1,?2,?3,?4)")
            .unwrap();
        for index in 0..10_000 {
            let id = ProjectId::new();
            let root = directory.path().join(format!("project-{index}"));
            std::fs::create_dir(&root).unwrap();
            insert
                .execute(rusqlite::params![
                    id.to_string(),
                    "Scratch project",
                    Timestamp::now().to_string(),
                    root.to_str().unwrap()
                ])
                .unwrap();
            projects.push(id);
        }
    }
    transaction.commit().unwrap();
    projects
}

#[tokio::test]
async fn inbox_reads_all_authorized_projects_beyond_former_scope_limit() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(&store, project, requester, directory.path().join("project"));
    let (decision, _) =
        create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    drop(store);
    let mut projects = seed_authorized_projects(&directory, &database);
    projects.push(project);
    let runtime = Runtime::open_local(directory.path()).await.unwrap();
    let context = DecisionReadContext::for_local_user(projects.clone()).unwrap();
    assert_inbox_filter(
        &runtime,
        &context,
        hull_core::DecisionInboxFilter::WaitingOnYou,
        decision.id,
    )
    .await;
    assert!(
        runtime
            .get_decision(&context, project, decision.id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        runtime
            .decision_history_page(&context, project, decision.id, None)
            .await
            .is_ok()
    );
    assert_large_scope_denials(&runtime, project, decision.id, projects).await;
}

async fn assert_large_scope_denials(
    runtime: &Runtime,
    project: ProjectId,
    decision: DecisionId,
    mut projects: Vec<ProjectId>,
) {
    let excluded = DecisionReadContext::for_local_user(
        projects
            .iter()
            .copied()
            .filter(|id| *id != project)
            .collect(),
    )
    .unwrap();
    assert!(
        runtime
            .get_decision(&excluded, project, decision)
            .await
            .unwrap()
            .is_none()
    );
    projects.push(ProjectId::new());
    let invalid = DecisionReadContext::for_local_user(projects).unwrap();
    assert!(matches!(
        runtime
            .decision_inbox_page(
                &invalid,
                hull_core::DecisionInboxFilter::WaitingOnYou,
                None,
                10
            )
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    assert!(matches!(
        DecisionReadContext::for_local_user(Vec::new()),
        Err(RuntimeError::InvalidDecisionReadContext)
    ));
}
