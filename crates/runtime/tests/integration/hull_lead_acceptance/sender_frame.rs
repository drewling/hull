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
            .runtime
            .project_roster(project, 10)
            .await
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
