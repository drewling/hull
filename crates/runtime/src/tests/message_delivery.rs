use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn user_seat_message_is_artifact_backed_and_held_replay_never_dispatches() {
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
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("openai"),
            name: "OpenAI fixture".into(),
            adapter: Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        }],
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

    let delivery = HeldDeliveryId::new();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the latest customer feedback".into(),
        }],
    );
    let input = DeliverSeatMessageInput {
        command_id: CommandId::new(),
        delivery,
        project,
        seat,
        expected_generation: None,
        expected_control_revision: 1,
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
    let result = runtime.deliver_seat_message(input.clone()).await.unwrap();
    let SeatMessageDelivery::Held { record, receipt } = result else {
        panic!("paused user message should be held");
    };
    assert_eq!(record.source.actor, Actor::User);
    assert_eq!(record.source.command, input.command_id);
    assert_eq!(record.id, delivery);
    let artifact_path = root
        .path()
        .join("artifacts")
        .join(record.payload.path.as_str());
    let artifact_bytes = std::fs::read(artifact_path).unwrap();
    assert_eq!(
        ContentHash::sha256(&artifact_bytes),
        record.payload.content_hash
    );
    assert_eq!(
        serde_json::from_slice::<Message>(&artifact_bytes).unwrap(),
        input.message
    );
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
    let replay = runtime.deliver_seat_message(input.clone()).await.unwrap();
    let SeatMessageDelivery::Held {
        record: replay_record,
        receipt: replay_receipt,
    } = replay
    else {
        panic!("retry must return the original held disposition even after policy changes");
    };
    assert_eq!(replay_record, record);
    assert_eq!(replay_receipt, receipt);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

    let mut admitted_input = input;
    admitted_input.command_id = CommandId::new();
    admitted_input.delivery = HeldDeliveryId::new();
    admitted_input.expected_control_revision = 2;
    admitted_input.message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the latest customer feedback again".into(),
        }],
    );
    admitted_input.execution.run = RunId::new();
    admitted_input.execution.attempt = AttemptId::new();
    let admitted = runtime
        .deliver_seat_message(admitted_input.clone())
        .await
        .unwrap();
    assert!(matches!(
        admitted,
        SeatMessageDelivery::Submitted { run, .. } if run == admitted_input.execution.run
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
}
