use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, CommandId, ContentHash, DecisionAnswer,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Generation,
    OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, ReviewLink, Scope, SeatId, TaskId,
    Timestamp,
};
use hull_runtime::{
    DecisionReadContext, ReviewLinkActivation, Runtime, RuntimeCommand, RuntimeError,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput, Store,
    StoreError,
};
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

async fn create_project_and_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    create_project_and_seat_at_root(runtime, project, seat, std::env::temp_dir()).await;
}

async fn create_project_and_seat_at_root(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    root: std::path::PathBuf,
) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "W3b decision acceptance".into(),
            root: Some(root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Requester".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
}

fn create_work_and_fence(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
) -> (TaskId, QueueItemId, OwnerFence) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "W3b blocked obligation".into(),
            outcome: "The routed decision is answered".into(),
            done_condition: "The obligation can continue".into(),
            first_obligation: item,
            owner: seat,
            source_revision: None,
        })
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "w3b-runtime-acceptance",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    operation.complete_without_generation(store).unwrap();
    (task, item, fence)
}

fn decision_request(
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
    item: QueueItemId,
    generation: Generation,
    created_at: Timestamp,
) -> DecisionRequest {
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(item),
            requester,
            requester_generation: generation,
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
            count: 0,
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
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

async fn create_and_route_to_user(
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    created_at: Timestamp,
) -> (DecisionRequest, OwnerFence) {
    create_and_route_to_user_with_review_links(
        runtime,
        store,
        project,
        requester,
        created_at,
        Vec::new(),
    )
    .await
}

async fn create_and_route_to_user_with_review_links(
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    created_at: Timestamp,
    review_links: Vec<ReviewLink>,
) -> (DecisionRequest, OwnerFence) {
    let (task, item, fence) = create_work_and_fence(store, project, requester);
    let mut request =
        decision_request(project, requester, task, item, fence.generation, created_at);
    request.evidence = review_links
        .iter()
        .filter_map(|link| match link {
            ReviewLink::Artifact { target, .. } => Some(target.clone()),
            _ => None,
        })
        .collect();
    request.review_links = review_links;
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request: request.clone(),
        }))
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::AdvanceDecisionRoute(
            AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision: request.id,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(requester),
                fence: Some(fence),
                user_override_reason: None,
            },
        ))
        .await
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    store
        .release_owner(fence, "w3b-runtime-acceptance", &operation.as_ref())
        .unwrap();
    operation.complete_without_generation(store).unwrap();
    (request, fence)
}

fn manual_answer(request: &DecisionRequest, command: CommandId) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: request.id,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command,
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: request.response_options[0].id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("keep".into()),
            },
            proposal: None,
            model_proposal: None,
            note: None,
        },
        fence: None,
        continuation_wake: None,
    }
}

#[tokio::test]
async fn runtime_review_link_activation_revalidates_authorized_current_link() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("review-links.sqlite3");
    let (runtime, store) = make_runtime(&directory, &database);
    let project = ProjectId::new();
    let requester = SeatId::new();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::write(project_root.join("README.md"), "project review file").unwrap();
    let binary_content = vec![0, 255, 13, 10];
    std::fs::write(project_root.join("binary.dat"), &binary_content).unwrap();
    std::fs::write(project_root.join("oversized.bin"), vec![0; 1_048_577]).unwrap();
    let artifact_path = directory
        .path()
        .join("artifacts")
        .join(project.to_string())
        .join("artifacts/review.txt");
    std::fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    std::fs::write(&artifact_path, "review artifact").unwrap();
    create_project_and_seat_at_root(&runtime, project, requester, project_root.clone()).await;

    let link = ReviewLink::Url {
        label: "Review issue".into(),
        target: "https://example.com/issues/42".into(),
    };
    let project_file = ReviewLink::ProjectFile {
        label: "Readme".into(),
        target: ProjectRelativePath::new("README.md").unwrap(),
    };
    let artifact = ReviewLink::Artifact {
        label: "Evidence".into(),
        target: ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/artifacts/review.txt")).unwrap(),
            content_hash: ContentHash::sha256(b"review artifact"),
            media_type: Some("text/plain".into()),
        },
    };
    let binary_file = ReviewLink::ProjectFile {
        label: "Binary data".into(),
        target: ProjectRelativePath::new("binary.dat").unwrap(),
    };
    let oversized_file = ReviewLink::ProjectFile {
        label: "Oversized file".into(),
        target: ProjectRelativePath::new("oversized.bin").unwrap(),
    };
    let (request, _) = Box::pin(create_and_route_to_user_with_review_links(
        &runtime,
        &store,
        project,
        requester,
        Timestamp::from_utc(chrono::Utc::now()),
        vec![
            link.clone(),
            project_file.clone(),
            artifact.clone(),
            binary_file.clone(),
            oversized_file.clone(),
        ],
    ))
    .await;
    let authorized = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_eq!(
        runtime
            .get_decision(&authorized, project, request.id)
            .await
            .unwrap()
            .unwrap()
            .source_run,
        None,
        "legacy decisions without run provenance retain project-scoped artifact activation"
    );

    assert_review_url_activation(&runtime, &authorized, project, request.id, &link).await;
    let file_cases = ReviewLinkFileCases {
        project_file: &project_file,
        artifact: &artifact,
        binary_file: &binary_file,
        oversized_file: &oversized_file,
        artifact_path: &artifact_path,
        binary_content,
    };
    assert_review_file_activation(&runtime, &authorized, project, request.id, file_cases).await;
}

struct ReviewLinkFileCases<'a> {
    project_file: &'a ReviewLink,
    artifact: &'a ReviewLink,
    binary_file: &'a ReviewLink,
    oversized_file: &'a ReviewLink,
    artifact_path: &'a std::path::Path,
    binary_content: Vec<u8>,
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
            .authorized_review_link_url(authorized, project, decision, link)
            .await
            .unwrap(),
        Some(url::Url::parse("https://example.com/issues/42").unwrap())
    );
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, link)
            .await
            .unwrap(),
        Some(ReviewLinkActivation::ExternalUrl(
            url::Url::parse("https://example.com/issues/42").unwrap()
        ))
    );

    let stale = ReviewLink::Url {
        label: "Review issue".into(),
        target: "https://example.com/issues/43".into(),
    };
    assert_eq!(
        runtime
            .authorized_review_link_url(authorized, project, decision, &stale)
            .await
            .unwrap(),
        None
    );
    let unauthorized = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    assert_eq!(
        runtime
            .authorized_review_link_url(&unauthorized, project, decision, link)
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
            .authorized_review_link_url(authorized, project, decision, &unsafe_url)
            .await
            .unwrap(),
        None
    );
}

async fn assert_review_file_activation(
    runtime: &Runtime,
    authorized: &DecisionReadContext,
    project: ProjectId,
    decision: DecisionId,
    cases: ReviewLinkFileCases<'_>,
) {
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, cases.project_file)
            .await
            .unwrap(),
        Some(ReviewLinkActivation::FilePreview {
            label: "Readme".into(),
            file_name: "README.md".into(),
            media_type: None,
            content: b"project review file".to_vec(),
        })
    );

    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, cases.artifact)
            .await
            .unwrap(),
        Some(ReviewLinkActivation::FilePreview {
            label: "Evidence".into(),
            file_name: "review.txt".into(),
            media_type: Some("text/plain".into()),
            content: b"review artifact".to_vec(),
        })
    );
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, cases.binary_file)
            .await
            .unwrap(),
        Some(ReviewLinkActivation::FilePreview {
            label: "Binary data".into(),
            file_name: "binary.dat".into(),
            media_type: None,
            content: cases.binary_content,
        })
    );
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, cases.oversized_file)
            .await
            .unwrap(),
        None
    );

    std::fs::write(cases.artifact_path, "changed artifact").unwrap();
    assert_eq!(
        runtime
            .authorized_review_link_activation(authorized, project, decision, cases.artifact)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn runtime_decision_command_replay_precedes_fresh_state_validation() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("w3b.sqlite3");
    let (runtime, store) = make_runtime(&directory, &database);
    let project = ProjectId::new();
    let requester = SeatId::new();
    create_project_and_seat(&runtime, project, requester).await;

    let (request, _) = Box::pin(create_and_route_to_user(
        &runtime,
        &store,
        project,
        requester,
        Timestamp::from_utc(chrono::Utc::now()),
    ))
    .await;
    let command = CommandId::new();
    let answer = manual_answer(&request, command);
    let receipt = runtime
        .submit(RuntimeCommand::AnswerDecision(answer.clone()))
        .await
        .unwrap();

    // The decision is now terminal and no longer at revision 2. Exact replay must still resolve
    // from its receipt before checking that stale pre-answer revision.
    assert_eq!(
        runtime
            .submit(RuntimeCommand::AnswerDecision(answer.clone()))
            .await
            .unwrap(),
        receipt
    );

    let mut changed = answer;
    changed.answer.note = Some("different payload under the same command id".into());
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::AnswerDecision(changed))
            .await,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
}

#[tokio::test]
async fn runtime_decision_reads_bind_project_context_and_freeze_cursor_high_water() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("w3b.sqlite3");
    let (runtime, store) = make_runtime(&directory, &database);
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let requester = SeatId::new();
    let other_requester = SeatId::new();
    create_project_and_seat(&runtime, project, requester).await;
    create_project_and_seat(&runtime, other_project, other_requester).await;

    let first_time = Timestamp::from_utc(chrono::Utc::now());
    let (first, _) = Box::pin(create_and_route_to_user(
        &runtime, &store, project, requester, first_time,
    ))
    .await;
    let second_time = Timestamp::from_utc(first_time.as_utc() + chrono::Duration::seconds(1));
    let (second, _) = Box::pin(create_and_route_to_user(
        &runtime,
        &store,
        project,
        requester,
        second_time,
    ))
    .await;
    let other_time = Timestamp::from_utc(first_time.as_utc() + chrono::Duration::seconds(2));
    let (foreign, _) = Box::pin(create_and_route_to_user(
        &runtime,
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
            hull_store::DecisionInboxFilter::WaitingOnYou,
            None,
            1,
        )
        .await
        .unwrap();
    assert_eq!(first_page.decisions.len(), 1);
    assert_eq!(first_page.decisions[0].request.id, first.id);
    let cursor = first_page
        .next
        .expect("second authorized decision has a next page");

    // A new decision after page one must not enter this existing cursor chain.
    let third_time = Timestamp::from_utc(first_time.as_utc() + chrono::Duration::seconds(3));
    let (third, _) = Box::pin(create_and_route_to_user(
        &runtime, &store, project, requester, third_time,
    ))
    .await;
    let second_page = runtime
        .decision_inbox_page(
            &context,
            hull_store::DecisionInboxFilter::WaitingOnYou,
            Some(cursor.clone()),
            10,
        )
        .await
        .unwrap();
    assert_eq!(second_page.high_water, first_page.high_water);
    assert_eq!(
        second_page
            .decisions
            .iter()
            .map(|snapshot| snapshot.request.id)
            .collect::<Vec<_>>(),
        vec![second.id]
    );
    assert!(
        !second_page
            .decisions
            .iter()
            .any(|snapshot| snapshot.request.id == third.id || snapshot.request.id == foreign.id)
    );

    // Notification DTO serialization is a metadata-only projection, not decision content.
    let notifications = runtime
        .decision_outbox_page(&context, None, 100)
        .await
        .unwrap();
    assert!(
        notifications
            .notifications
            .iter()
            .any(|notice| notice.decision == first.id)
    );
    let serialized = serde_json::to_string(&notifications.notifications).unwrap();
    assert!(!serialized.contains("Which safe option should be used?"));
    assert!(!serialized.contains("keep"));

    assert!(matches!(
        runtime
            .decision_history_page(&context, other_project, foreign.id, None, 10)
            .await,
        Err(RuntimeError::Store(StoreError::DecisionNotFound))
    ));
}

#[test]
fn local_user_decision_context_rejects_empty_and_over_limit_scope() {
    assert!(matches!(
        DecisionReadContext::for_local_user(Vec::new()),
        Err(RuntimeError::InvalidDecisionReadContext)
    ));
    let too_many = (0..10_001).map(|_| ProjectId::new()).collect();
    assert!(matches!(
        DecisionReadContext::for_local_user(too_many),
        Err(RuntimeError::InvalidDecisionReadContext)
    ));
}
