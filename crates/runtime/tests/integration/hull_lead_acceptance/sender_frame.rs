use super::*;

async fn start_worker(runtime: &Runtime, project: ProjectId, sender: SeatId) -> RunId {
    let task = hull_core::TaskId::new();
    runtime
        .create_task(project, task, "Report".into(), sender)
        .await
        .unwrap();
    let run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: sender,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Report to Hull".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: Some((hull_core::Scope::of_project(project), task)),
                    route: RouteId::from("lead-route"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    run
}

async fn configure_sender(garden: &Garden, sender: SeatId, name: String) {
    garden
        .runtime
        .create_seat(garden.project, sender, name, "worker".into())
        .await
        .unwrap();
    let revision = garden
        .runtime
        .seat_model_selection(garden.project, sender)
        .await
        .unwrap()
        .selection
        .revision;
    garden
        .runtime
        .request_seat_model_change(
            garden.project,
            sender,
            revision,
            SeatModelRoute::new("lead-route").unwrap(),
        )
        .await
        .unwrap();
}

fn assert_escaped_frame_and_reply(host: &ScriptedProvider, project: ProjectId, sender: SeatId) {
    host.requests(|requests| {
        let texts = requests[0]
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = format!(
            "Message from {}\\\\n\\u{{7}}Injected on Garden",
            "猫".repeat(160)
        );
        assert!(
            texts.iter().any(|text| text.contains(&expected)
                && text.contains("report-token")
                && text.contains(&project.to_string())
                && text.contains(&sender.to_string())),
            "{texts:?}"
        );
        assert!(
            format!("{:?}", requests[1].messages.last().unwrap())
                .contains("Message accepted for delivery")
        );
    });
}

#[tokio::test]
async fn escaped_project_sender_can_receive_an_explicit_id_reply() {
    let root = tempfile::tempdir().unwrap();
    let (project, sender) = (ProjectId::new(), SeatId::new());
    let host = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "reply",
            "send_message",
            serde_json::json!({"project_id":project,"seat_id":sender,"text":"reply-token"}),
        ),
        text_turn("Replied"),
    ]));
    let worker = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "report",
            "send_message",
            serde_json::json!({"to":"hull","text":"report-token"}),
        ),
        text_turn("Reported"),
        text_turn("Received reply"),
    ]));
    let garden = garden_with_project(project, root.path(), host.clone(), worker.clone()).await;
    let canonical = format!("{}\\\n\u{7}Injected", "猫".repeat(160));
    configure_sender(&garden, sender, canonical.clone()).await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    let run = start_worker(&garden.runtime, project, sender).await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == sender && event.run != run {
                break;
            }
        }
    })
    .await
    .expect("the explicit-ID reply starts the sender seat");
    assert_eq!(
        garden
            .store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .iter()
            .find(|seat| seat.id == sender)
            .unwrap()
            .name,
        canonical
    );
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_escaped_frame_and_reply(&host, project, sender);
    worker.requests(|requests| assert!(requests.iter().flat_map(|request| &request.messages).flat_map(Message::content).any(|block| matches!(block, ContentBlock::Text { text } if text.contains("reply-token")))));
}

#[tokio::test]
async fn escaped_same_project_sender_frame_matches_the_pinned_delivery() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let sender = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "report",
            "send_message",
            serde_json::json!({"project_id":project,"text":"report-token"}),
        ),
        text_turn("Reported"),
        text_turn("Handled"),
    ]));
    let garden = garden_with_project(
        project,
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        provider.clone(),
    )
    .await;
    let canonical = "Worker\n\u{7}Name";
    configure_sender(&garden, sender, canonical.into()).await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    start_worker(&garden.runtime, project, sender).await;
    let task = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == garden.lead {
                break garden
                    .runtime
                    .run_record(event.project, event.run)
                    .await
                    .unwrap()
                    .unwrap()
                    .context
                    .task()
                    .unwrap();
            }
        }
    })
    .await
    .expect("the project lead receives the pinned message");
    let input = garden
        .runtime
        .task_execution_input(project, task)
        .await
        .unwrap();
    assert_eq!(input.messages.len(), 1);
    let message = &input.messages[0];
    assert_eq!(message.sender_label(), Some(canonical));
    assert!(message.content().iter().any(|block| matches!(block, ContentBlock::Text { text }
        if text.contains("Message from Worker\\n\\u{7}Name (a teammate on this project)")
            && text.contains(&project.to_string()) && text.contains(&sender.to_string()) && text.contains("report-token"))));
    assert!(
        garden
            .store
            .pending_messages(Some(project))
            .unwrap()
            .is_empty()
    );
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn reopened_runtime(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
) -> (Runtime, Store) {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, id) = route("lead-route");
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![],
        None,
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("lead-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            )),
            configured_routes: vec![RouteId::from("lead-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    (runtime, store)
}

async fn seed_legacy_pending(
    garden: &Garden,
    sender: SeatId,
    task: hull_core::TaskId,
) -> (Message, hull_core::ArtifactRef, hull_store::PendingMessage) {
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: garden.lead,
        work: Some((garden.project, task)),
        from_seat: sender,
        text: "do work".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    let old_frame = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender\n\u{7}Injected (a teammate on this project):\n\ndo work"
                .into(),
        }],
    )
    .with_sender_label("Sender\n\u{7}Injected".into());
    let pin = garden
        .runtime
        .write_task_execution_input_artifact(garden.project, task, vec![old_frame.clone()])
        .await
        .unwrap();
    garden
        .runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: hull_core::Scope::of_project(garden.project),
            title: "do work".into(),
            outcome: "do work".into(),
            done_condition: "Done".into(),
            owner: garden.lead,
        })
        .await
        .unwrap();
    garden
        .runtime
        .set_work_execution_input(garden.project, task, 0, pin.clone())
        .await
        .unwrap();
    // Simulate an already-committed old pending row without asking today's enqueue path to validate old framing.
    garden
        .store
        .insert_pending_message(&pending, None, None)
        .unwrap();
    (old_frame, pin, pending)
}

async fn start_pinned_delivery(
    runtime: &Runtime,
    store: &Store,
    root: &std::path::Path,
    target: (ProjectId, SeatId),
    started: &tokio::sync::Notify,
) {
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    runtime
        .open_projects_with_pending_messages(root)
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), admitted.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.owner, target.1);
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(store.pending_messages(Some(target.0)).unwrap().is_empty());
    runtime
        .open_projects_with_pending_messages(root)
        .await
        .unwrap();
    assert!(admitted.try_recv().is_err());
}

fn assert_replay_rejected(store: &Store, pending: &hull_store::PendingMessage, frame: &Message) {
    let (project, task) = pending.work.unwrap();
    let replay = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: pending.seat,
        route_id: "lead-route".into(),
        model: "scripted".into(),
    };
    assert!(matches!(
        store.admit_generate(
            &replay,
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: Some(frame),
                pending_message: Some(pending),
                ..Default::default()
            }
        ),
        Err(hull_store::StoreError::InvalidTransition)
    ));
    assert!(
        store
            .run_record(Some(project), replay.id)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn previously_pinned_sender_frame_survives_reopen_and_is_not_replayed() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("handled")])
            .with_gate(started.clone(), release.clone()),
    );
    let garden = garden_with_providers(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        provider.clone(),
    )
    .await;
    let sender = SeatId::new();
    garden
        .runtime
        .create_seat(
            garden.project,
            sender,
            "Sender\n\u{7}Injected".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let task = hull_core::TaskId::new();
    let (frame, pin, pending) = seed_legacy_pending(&garden, sender, task).await;
    let pin_path = root.path().join("artifacts").join(pin.path.as_str());
    let bytes = std::fs::read(&pin_path).unwrap();
    let (project, lead) = (garden.project, garden.lead);
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(garden);
    let (runtime, store) = reopened_runtime(root.path(), provider.clone()).await;
    start_pinned_delivery(&runtime, &store, root.path(), (project, lead), &started).await;
    assert_replay_rejected(&store, &pending, &frame);
    assert_eq!(provider.request_count(), 1);
    assert_eq!(
        runtime
            .task_execution_input(project, task)
            .await
            .unwrap()
            .messages,
        vec![frame.clone()]
    );
    assert_eq!(std::fs::read(pin_path).unwrap(), bytes);
    provider
        .requests(|requests| assert!(requests[0].messages.iter().any(|message| message == &frame)));
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 1);
}
