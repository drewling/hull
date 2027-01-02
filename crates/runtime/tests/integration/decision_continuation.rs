use hull_core::CreateWorkInput;
use hull_core::{
    Actor, BlockedWorkContext, CommandId, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionState, DecisionUrgency, ProjectId, ReviewLink, RunId, Scope, SeatId, TaskId, Timestamp,
};
use hull_runtime::{DecisionReadContext, Runtime, RuntimeError};
use hull_store::{CreateDecisionInput, Store};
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
            scope: Scope::of_project(project),
            title: "W3b blocked obligation".into(),
            outcome: "The routed decision is answered".into(),
            done_condition: Some("The obligation can continue".into()),
            owner: seat,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Do the requested work.",
            )],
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
        scope: hull_core::DecisionScope::Project(Scope::of_project(project)),
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            requester,
        },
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
    (request, owner)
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

/// Two questions in one batch: only the first reaches the Inbox, and the second is held as a
/// pause, not a failure, so the seat can ask it once after the answer.
#[tokio::test]
async fn a_second_question_in_one_batch_is_held_and_can_be_asked_after_the_answer() {
    use hull_core::{ContentBlock, Message, Role, ToolOutcome};
    use hull_runtime::{DecisionInboxFilter, testing::*};

    let ask = |call, question: &str| {
        (
            call,
            "project.ask_user",
            serde_json::json!({"question": question, "options": ["Yes"]}),
        )
    };
    let held = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = held.clone();
    let provider = std::sync::Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call, messages| {
            if call == 0 {
                return tool_calls_turn(&[
                    ask("first", "Change the model?"),
                    ask("second", "Publish anyway?"),
                ]);
            }
            let held_calls = messages
                .iter()
                .flat_map(Message::content)
                .filter(|block| {
                    matches!(block, ContentBlock::ToolResult(result)
                        if matches!(result.outcome(), ToolOutcome::Error { code, .. }
                            if code == ToolOutcome::AWAITING_USER))
                })
                .count();
            seen.store(held_calls, std::sync::atomic::Ordering::SeqCst);
            tool_calls_turn(&[ask("again", "Publish anyway?")])
        },
    ));
    let directory = TempDir::new().unwrap();
    let (routes, providers) =
        crate::scripted_registry("scripted", "scripted", "scripted", provider.clone());
    let runtime = Runtime::open_with_providers(directory.path(), routes, providers)
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec!["scripted".into()],
            ..hull_runtime::HostProviderRouteSettings::default()
        })
        .unwrap();
    let run = RunId::new();
    runtime
        .send_to_seat(hull_runtime::DeliverSeatMessageInput {
            steer_busy: false,
            seat: SeatId::HULL_LEAD,
            message: Message::from_text(Role::User, "Ask me both"),
            execution: hull_runtime::SeatMessageExecution {
                run,
                work: None,
                max_output_tokens: None,
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let open = async || {
        runtime
            .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
            .await
            .unwrap()
            .decisions
    };
    let first = open().await;
    assert_eq!(first.len(), 1);
    runtime.start_routine_scheduler(None).unwrap();
    let answer = manual_answer(&first[0].request);
    runtime.answer_decision(answer).await.unwrap();
    let mut changes = runtime.subscribe_changes();
    // The answer's turn is owed from the moment the answer is saved.
    while runtime.has_outstanding_work() {
        changes.recv().await.unwrap();
    }
    assert_eq!(provider.request_count(), 2);
    assert_eq!(held.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(open().await.len(), 1, "the held question is asked once");
}

#[tokio::test]
async fn connected_answer_requires_a_current_control_grant_and_exact_choice() {
    use hull_core::{DecisionResponsePayload, DecisionValue};
    use hull_runtime::QuestionAccess::{Control, Read};
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path().join("hull.sqlite")).unwrap();
    let (project, seat) = (ProjectId::new(), SeatId::new());
    create_project_and_seat_at_root(&store, project, seat, dir.path().join("first"));
    let other = ProjectId::new();
    create_project_and_seat_at_root(&store, other, SeatId::new(), dir.path().join("other"));
    let (request, _) = create_and_route_to_user(&store, project, seat, Timestamp::now()).await;
    drop(store);
    let runtime = Runtime::open_local(dir.path()).await.unwrap();
    let share = |access| runtime.share_question(project, request.id, access);
    let read = share(Read);
    let question = read.read().await.unwrap();
    let choice = &question.options[0];
    let value = |s: &str| DecisionResponsePayload::Choose {
        value: DecisionValue::Text(s.to_owned()),
    };
    let payload = value(&choice.label);
    assert!(
        read.answer(&question, choice.id, payload.clone())
            .await
            .is_err()
    );
    let wrong = runtime.share_question(other, request.id, Control);
    assert!(wrong.read().await.is_err());
    let revoked = share(Control);
    let stale = revoked.read().await.unwrap();
    revoked.clone().revoke().await;
    assert!(
        revoked
            .answer(&stale, choice.id, payload.clone())
            .await
            .is_err()
    );
    let client = share(Control);
    assert!(
        client
            .answer(&stale, choice.id, payload.clone())
            .await
            .is_err()
    );
    let current = client.read().await.unwrap();
    let competitor = share(Control);
    let losing_draft = competitor.read().await.unwrap();
    let mut changed = current.clone();
    changed.revision = current.revision.next().unwrap();
    assert!(
        client
            .answer(&changed, choice.id, payload.clone())
            .await
            .is_err()
    );
    assert!(
        client
            .answer(&current, choice.id, value("not the chosen option"))
            .await
            .is_err()
    );
    assert!(read.read().await.unwrap().answer.is_none());
    let receipt = client
        .answer(&current, choice.id, payload.clone())
        .await
        .unwrap();
    assert!(
        client
            .answer(&current, choice.id, value("mutated"))
            .await
            .is_err()
    );
    let conflict = competitor
        .answer(&losing_draft, choice.id, payload)
        .await
        .unwrap_err();
    assert_eq!(
        conflict.answer_rejection(),
        Some(hull_runtime::AnswerRejection::QuestionChanged)
    );
    let record = read.read().await.unwrap();
    assert_eq!(record.answer, Some(receipt));
    assert_eq!(record.revision, current.revision.next().unwrap());
    assert!(wrong.read().await.is_err());
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}
