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

fn make_runtime(directory: &TempDir, database: &std::path::Path) -> (Runtime, Store) {
    let store = Store::open(database).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    (runtime, store)
}

async fn create_project_and_seat_at_root(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    root: std::path::PathBuf,
) {
    std::fs::create_dir_all(&root).unwrap();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "W3b decision acceptance".into(),
            root,
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        )
        .await
        .unwrap();
}

fn create_work(store: &Store, project: ProjectId, seat: SeatId) -> (TaskId, TaskId, SeatId) {
    let task = TaskId::new();
    let item = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "W3b blocked obligation".into(),
            outcome: "The routed decision is answered".into(),
            done_condition: "The obligation can continue".into(),
            owner: seat,
            source_revision: None,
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
            command_id: CommandId::new(),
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
async fn answer_rejections_distinguish_definitive_failures_from_unknown_retries() {
    use hull_core::{AnswerOrigin, DecisionAnswer, DecisionResponsePayload, DecisionValue};
    use hull_runtime::{AnswerDecisionInput, AnswerRejection};

    let directory = TempDir::new().unwrap();
    let (runtime, store) = make_runtime(&directory, &directory.path().join("answers.sqlite3"));
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(
        &runtime,
        project,
        requester,
        directory.path().join("project"),
    )
    .await;
    let (request, _) = create_and_route_to_user(&store, project, requester, Timestamp::now()).await;
    let mut input = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: request.id,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: request.response_options[0].id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Yes".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    };
    let stale = runtime.answer_decision(input.clone()).await.unwrap_err();
    assert_eq!(
        stale.answer_rejection(),
        Some(AnswerRejection::QuestionChanged)
    );
    input.answer.expected_revision = DecisionRevision::FIRST.next().unwrap();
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
    input.answer.note = Some("different payload".into());
    let conflict = runtime.answer_decision(input).await.unwrap_err();
    assert_eq!(
        conflict.answer_rejection(),
        None,
        "ambiguous command conflicts retain the command"
    );
}

#[test]
fn wrapped_invalid_answer_keeps_generic_store_diagnostic() {
    let error = RuntimeError::Store(StoreError::caused(
        StoreError::InvalidDecision,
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
    use hull_core::{
        AnswerOrigin, DecisionAnswer, DecisionInboxFilter, DecisionResponsePayload, DecisionValue,
    };
    use hull_runtime::AnswerDecisionInput;

    let directory = TempDir::new().unwrap();
    let (runtime, store) = make_runtime(&directory, &directory.path().join("inbox.sqlite3"));
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(
        &runtime,
        project,
        requester,
        directory.path().join("project"),
    )
    .await;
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
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(
        page.decisions
            .iter()
            .map(|item| item.request.id)
            .collect::<Vec<_>>(),
        vec![waiting.id]
    );
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::InProgressElsewhere, None, 10)
        .await
        .unwrap();
    assert_eq!(
        page.decisions
            .iter()
            .map(|item| item.request.id)
            .collect::<Vec<_>>(),
        vec![in_progress.id]
    );
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: waiting.id,
                expected_revision: DecisionRevision::FIRST.next().unwrap(),
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: waiting.response_options[0].id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Yes".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .await
        .unwrap();
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::Answered, None, 10)
        .await
        .unwrap();
    assert_eq!(
        page.decisions
            .iter()
            .map(|item| item.request.id)
            .collect::<Vec<_>>(),
        vec![waiting.id]
    );
}

#[tokio::test]
async fn inbox_rejects_invalid_page_limits_and_cursors() {
    let directory = TempDir::new().unwrap();
    let (runtime, _) = make_runtime(&directory, &directory.path().join("inbox-errors.sqlite3"));
    let project = ProjectId::new();
    create_project_and_seat_at_root(
        &runtime,
        project,
        SeatId::new(),
        directory.path().join("project"),
    )
    .await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let filter = hull_core::DecisionInboxFilter::WaitingOnYou;
    assert!(matches!(
        runtime.decision_inbox_page(&context, filter, None, 0).await,
        Err(RuntimeError::Store(StoreError::LimitExceeded))
    ));
    assert!(matches!(
        runtime
            .decision_inbox_page(&context, filter, Some(DecisionId::new()), 10)
            .await,
        Err(RuntimeError::Store(StoreError::InvalidDecisionCursor))
    ));
}

#[tokio::test]
async fn runtime_review_url_activation_revalidates_authorized_current_link() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("review-links.sqlite3");
    let (runtime, store) = make_runtime(&directory, &database);
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat_at_root(
        &runtime,
        project,
        requester,
        directory.path().join("project"),
    )
    .await;

    let link = ReviewLink::Url {
        label: "Review issue".into(),
        target: "https://example.com/issues/42".into(),
    };
    let (request, _) = Box::pin(create_and_route_to_user_with_review_links(
        &store,
        project,
        requester,
        Timestamp::now(),
        vec![link.clone()],
    ))
    .await;
    let authorized = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_review_url_activation(&runtime, &authorized, project, request.id, &link).await;
}

async fn assert_review_url_activation(
    runtime: &Runtime,
    authorized: &DecisionReadContext,
    project: ProjectId,
    decision: DecisionId,
    link: &ReviewLink,
) {
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, link)
            .await
            .unwrap(),
        Some(hull_runtime::ReviewLinkActivation::ExternalUrl(
            url::Url::parse("https://example.com/issues/42").unwrap(),
        ))
    );

    let stale = ReviewLink::Url {
        label: "Review issue".into(),
        target: "https://example.com/issues/43".into(),
    };
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, &stale)
            .await
            .unwrap(),
        None
    );
    let unauthorized = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    assert_eq!(
        runtime
            .authorized_review_link_activation(&unauthorized, project, decision, link)
            .await
            .unwrap(),
        None
    );
    let unsafe_url = ReviewLink::Url {
        label: "Unsafe scheme".into(),
        target: "javascript:alert(1)".into(),
    };
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, &unsafe_url)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn runtime_decision_reads_bind_project_context_and_page_by_id() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("w3b.sqlite3");
    let (runtime, store) = make_runtime(&directory, &database);
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let requester = SeatId::new();
    let other_requester = SeatId::new();
    let project_root = directory.path().join("project");
    let other_project_root = directory.path().join("other-project");
    create_project_and_seat_at_root(&runtime, project, requester, project_root).await;
    create_project_and_seat_at_root(&runtime, other_project, other_requester, other_project_root)
        .await;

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

    let third_time = at(3);
    let (third, _) = Box::pin(create_and_route_to_user(
        &store, project, requester, third_time,
    ))
    .await;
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
            .decision_history_page(&context, other_project, foreign.id, None, 10)
            .await,
        Err(RuntimeError::Store(StoreError::DecisionNotFound))
    ));
}

#[test]
fn local_user_decision_context_requires_projects_and_accepts_large_scopes() {
    assert!(matches!(
        DecisionReadContext::for_local_user(Vec::new()),
        Err(RuntimeError::InvalidDecisionReadContext)
    ));
    let many_projects = (0..10_001).map(|_| ProjectId::new()).collect();
    assert!(DecisionReadContext::for_local_user(many_projects).is_ok());
}
