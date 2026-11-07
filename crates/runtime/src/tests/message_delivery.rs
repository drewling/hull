use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn user_seat_message_uses_generate_admission_and_replays_once() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = Route::new(
        RouteId::from("seat-message-test"),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "fixture-model",
        None,
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming].into_iter().collect(),
        },
    );
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let provider = ProviderRegistration {
        id: ProviderId::from("openai"),
        name: "OpenAI fixture".into(),
        adapter: Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    };
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route.clone()],
        vec![provider.clone()],
    )
    .unwrap();
    runtime
        .store_call(move |store| store.create_project(CommandId::new(), project, "Messages"))
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.create_seat(CommandId::new(), project, seat, "Builder", "builder")
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.create_task(
                CommandId::new(),
                project,
                task,
                "Review feedback",
                QueueItemId::new(),
                seat,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                hull_core::DeliveryPolicy::Paused,
            )
        })
        .await
        .unwrap();

    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the latest customer feedback".into(),
        }],
    );
    let expected_message = message.clone();
    let input = DeliverSeatMessageInput {
        command_id: CommandId::new(),
        project,
        seat,
        message,
        execution: SeatMessageExecution {
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: RouteId::from("seat-message-test"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("provider-routes.json").unwrap(),
                ContentHash::sha256(b"fixture route"),
            ),
            max_output_tokens: Some(32),
        },
    };
    let paused = runtime.deliver_seat_message(input.clone()).await;
    assert!(matches!(
        paused,
        Err(RuntimeError::Store(hull_store::StoreError::ControlBlocked))
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                1,
                hull_core::DeliveryPolicy::Automatic,
            )
        })
        .await
        .unwrap();
    let admitted = runtime.deliver_seat_message(input.clone()).await.unwrap();
    let SeatMessageDelivery::Submitted { run, receipt } = admitted else {
        panic!("a seat message without an active turn should submit as Generate");
    };
    assert_eq!(run, input.execution.run);
    let replay = runtime.deliver_seat_message(input).await.unwrap();
    assert!(matches!(
        replay,
        SeatMessageDelivery::Submitted {
            receipt: replay_receipt,
            ..
        } if replay_receipt == receipt
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    drop(runtime);

    let reloaded_runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![provider],
    )
    .unwrap();
    let transcript = reloaded_runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|turn| turn == &expected_message));
    let transcript_page = reloaded_runtime
        .transcript_content_page(project, run, None, 50, 64 * 1024)
        .await
        .unwrap();
    assert!(
        transcript_page
            .blocks
            .iter()
            .any(|block| &block.message == &expected_message),
        "the admitted user message must appear in the durable transcript page after Runtime reopens"
    );
}
