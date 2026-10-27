use super::*;

struct TeamCompositionProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    seat: SeatId,
}

impl Provider for TeamCompositionProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let seat = self.seat;
        let saw_tool_result = self.saw_tool_result.clone();
        Box::pin(async move {
            if invocation >= 5 {
                saw_tool_result.store(
                    request.messages().iter().any(|message| {
                        message
                            .content()
                            .iter()
                            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                    }),
                    Ordering::SeqCst,
                );
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("team updated".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }

            let mut pod_ids = Vec::new();
            for message in request.messages() {
                for block in message.content() {
                    let ContentBlock::ToolResult(result) = block else {
                        continue;
                    };
                    let ToolOutcome::Success { content } = result.outcome() else {
                        continue;
                    };
                    for content_block in content {
                        let ContentBlock::Text { text } = content_block else {
                            continue;
                        };
                        if let Some(id) = text
                            .strip_prefix("Created pod ")
                            .and_then(|text| text.strip_suffix('.'))
                        {
                            pod_ids.push(id.to_owned());
                        }
                    }
                }
            }
            let (name, arguments) = match invocation {
                0 => (
                    "project.create_pod",
                    serde_json::json!({"name": "Builders"}),
                ),
                1 => (
                    "project.create_pod",
                    serde_json::json!({"name": "Reviewers"}),
                ),
                2 => (
                    "project.set_seat_pod",
                    serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[0]}),
                ),
                3 => (
                    "project.set_seat_pod",
                    serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[1]}),
                ),
                _ => (
                    "project.set_seat_pod",
                    serde_json::json!({"seat": seat.to_string(), "pod": null}),
                ),
            };
            let provider_call_id = ProviderCallId::new(format!("team-call-{invocation}"))
                .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: name.into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn agent_can_create_pods_move_a_seat_and_leave_it_ungrouped() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(TeamCompositionProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_tool_result.clone(),
            seat,
        }),
        vec![
            ToolRegistration::project_create_pod(project),
            ToolRegistration::project_set_seat_pod(project),
        ],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Team composition".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "builder".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Organize the team".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Create two pods, move me from the first to the second, then unassign me",
            Some(64),
        ))
        .await
        .unwrap();

    let roster = runtime.project_roster(project, 20).await.unwrap();
    assert_eq!(roster.pods.len(), 2);
    assert_eq!(
        roster
            .pods
            .iter()
            .map(|pod| pod.name.as_str())
            .collect::<Vec<_>>(),
        ["Builders", "Reviewers"]
    );
    assert_eq!(roster.seats[0].pod, None);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 6);
    assert!(saw_tool_result.load(Ordering::SeqCst));

    let before_membership = runtime.startup_snapshot(project, 20).await.unwrap();
    let pod = roster.pods[0].id;
    for pod in [Some(pod), None] {
        runtime
            .submit(RuntimeCommand::SetSeatPod(SetSeatPodInput {
                command_id: CommandId::new(),
                project,
                seat,
                pod,
                actor: Actor::Seat(seat),
            }))
            .await
            .unwrap();
    }
    let after_membership = runtime.startup_snapshot(project, 20).await.unwrap();
    assert_eq!(before_membership.runs, after_membership.runs);
    assert_eq!(before_membership.seats, after_membership.seats);
}
