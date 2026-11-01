use super::*;

type TeamSnapshot = (
    Vec<hull_core::OwnerFence>,
    Vec<hull_store::OwnerLease>,
    Vec<hull_store::SeatLifecycleRecord>,
);

struct TeamCompositionProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    saw_denied_result: Arc<AtomicBool>,
    saw_team_schema: Arc<AtomicBool>,
    saw_project_roster: Arc<AtomicBool>,
    saw_plan_data: Arc<AtomicBool>,
    finish_after: usize,
    runtime: Arc<Mutex<Option<Runtime>>>,
    observations: Arc<Mutex<Vec<TeamSnapshot>>>,
    project: ProjectId,
    seat: SeatId,
    other_project_seat: Option<SeatId>,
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
        let project = self.project;
        let runtime = self.runtime.clone();
        let observations = self.observations.clone();
        let saw_tool_result = self.saw_tool_result.clone();
        let saw_denied_result = self.saw_denied_result.clone();
        let saw_team_schema = self.saw_team_schema.clone();
        let saw_project_roster = self.saw_project_roster.clone();
        let saw_plan_data = self.saw_plan_data.clone();
        let other_project_seat = self.other_project_seat;
        let finish_after = self.finish_after;
        Box::pin(async move {
            let runtime = runtime
                .lock()
                .map_err(|_| ProviderError::Transient)?
                .clone()
                .ok_or(ProviderError::Transient)?;
            let snapshot = runtime
                .startup_snapshot(project, 20)
                .await
                .map_err(|_| ProviderError::Transient)?;
            let run_owners = snapshot
                .runs
                .into_iter()
                .map(|run| run.context.owner)
                .collect();
            let owner_leases = snapshot.owners;
            observations
                .lock()
                .map_err(|_| ProviderError::Transient)?
                .push((run_owners, owner_leases, snapshot.seats));

            if request
                .tools()
                .iter()
                .any(|tool| tool.name.starts_with("project."))
            {
                saw_team_schema.store(true, Ordering::SeqCst);
            }
            if request.messages().iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::ToolResult(result)
                        if matches!(result.outcome(), ToolOutcome::Denied { .. }))
                })
            }) {
                saw_denied_result.store(true, Ordering::SeqCst);
            }
            if invocation == 1
                && let Some(roster) = project_roster_result(&request)
            {
                let ids = roster["seats"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry["id"].as_str())
                    .collect::<Vec<_>>();
                let local_seat = seat.to_string();
                let foreign_seat = other_project_seat.map(|seat| seat.to_string());
                saw_project_roster.store(
                    ids.contains(&local_seat.as_str())
                        && foreign_seat.is_none_or(|seat| !ids.contains(&seat.as_str()))
                        && roster["truncated"] == false,
                    Ordering::SeqCst,
                );
            }
            if invocation >= 2 && has_saved_plan_data(&request) {
                saw_plan_data.store(true, Ordering::SeqCst);
            }

            if invocation >= finish_after {
                saw_tool_result.store(has_tool_result(&request), Ordering::SeqCst);
                return Ok(text_response());
            }

            tool_response(invocation, seat, &request)
        })
    }
}

fn has_tool_result(request: &ProviderRequest) -> bool {
    request.messages().iter().any(|message| {
        message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
    })
}

fn has_saved_plan_data(request: &ProviderRequest) -> bool {
    request
        .messages()
        .iter()
        .flat_map(hull_core::Message::content)
        .any(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => content.iter().any(|block| match block {
                    ContentBlock::Text { text } => serde_json::from_str::<serde_json::Value>(text)
                        .is_ok_and(|value| {
                            value["source"] == "saved_todo_plan" && value["data"].is_object()
                        }),
                    _ => false,
                }),
                _ => false,
            },
            _ => false,
        })
}

fn created_pod_ids(request: &ProviderRequest) -> Vec<String> {
    request
        .messages()
        .iter()
        .flat_map(hull_core::Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => Some(content),
                ToolOutcome::Error { .. }
                | ToolOutcome::Denied { .. }
                | ToolOutcome::Unknown { .. }
                | ToolOutcome::Cancelled => None,
            },
            _ => None,
        })
        .flatten()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => text
                .strip_prefix("Created pod ")
                .and_then(|text| text.strip_suffix('.'))
                .map(str::to_owned),
            _ => None,
        })
        .collect()
}

fn project_roster_result(request: &ProviderRequest) -> Option<serde_json::Value> {
    request
        .messages()
        .iter()
        .flat_map(hull_core::Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => serde_json::from_str(text)
                        .ok()
                        .filter(|value: &serde_json::Value| value.get("seats").is_some()),
                    _ => None,
                }),
                ToolOutcome::Error { .. }
                | ToolOutcome::Denied { .. }
                | ToolOutcome::Unknown { .. }
                | ToolOutcome::Cancelled => None,
            },
            _ => None,
        })
}

fn tool_response(
    invocation: usize,
    seat: SeatId,
    request: &ProviderRequest,
) -> Result<ProviderStream, ProviderError> {
    let pod_ids = created_pod_ids(request);
    let listing_seats = invocation == 0
        && request
            .tools()
            .iter()
            .any(|tool| tool.name == "project.list_seats");
    let worker_turn = invocation == 0
        && !request
            .tools()
            .iter()
            .any(|tool| tool.name == "project.list_seats");
    let (name, arguments) = if listing_seats {
        ("project.list_seats", serde_json::json!({}))
    } else if worker_turn {
        (
            "project.read_seat_plan",
            serde_json::json!({"seat_id": seat.to_string()}),
        )
    } else {
        match invocation {
            1 => (
                "project.read_seat_plan",
                serde_json::json!({"seat_id": seat.to_string()}),
            ),
            2 => (
                "project.create_pod",
                serde_json::json!({"name": "Builders"}),
            ),
            3 => (
                "project.rename_pod",
                serde_json::json!({"pod": pod_ids[0], "name": "Platform"}),
            ),
            4 => (
                "project.create_pod",
                serde_json::json!({"name": "Reviewers"}),
            ),
            5 => (
                "project.set_seat_pod",
                serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[0]}),
            ),
            6 => (
                "project.set_seat_pod",
                serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[1]}),
            ),
            _ => (
                "project.set_seat_pod",
                serde_json::json!({"seat": seat.to_string(), "pod": null}),
            ),
        }
    };
    let provider_call_id = ProviderCallId::new(format!("team-call-{invocation}"))
        .map_err(|_| ProviderError::Transient)?;
    let fragment = serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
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
}

fn text_response() -> ProviderStream {
    Box::pin(stream::iter(vec![
        Ok(ProviderEvent::TextDelta("team updated".into())),
        Ok(ProviderEvent::Completed),
    ]))
}

fn team_tools(project: ProjectId) -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::project_create_pod(project),
        ToolRegistration::project_rename_pod(project),
        ToolRegistration::project_set_seat_pod(project),
        ToolRegistration::project_delegate_work(project),
        ToolRegistration::project_list_seats(project),
        ToolRegistration::project_read_seat_plan(project),
    ]
}



#[tokio::test]
async fn worker_cannot_dispatch_project_seat_lookup() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    let lead = SeatId::new();
    let task = TaskId::new();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Worker authorization")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    drop(store);

    let calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let saw_denied_result = Arc::new(AtomicBool::new(false));
    let saw_team_schema = Arc::new(AtomicBool::new(false));
    let observed_runtime = Arc::new(Mutex::new(None));
    let observations = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(TeamCompositionProvider {
        calls: calls.clone(),
        saw_tool_result: saw_tool_result.clone(),
        saw_denied_result: saw_denied_result.clone(),
        saw_team_schema: saw_team_schema.clone(),
        saw_project_roster: Arc::new(AtomicBool::new(false)),
        saw_plan_data: Arc::new(AtomicBool::new(false)),
        finish_after: 1,
        runtime: observed_runtime.clone(),
        observations,
        project,
        seat: worker,
        other_project_seat: None,
    });
    let runtime = test_runtime_with_tools(root.path(), provider, team_tools(project));
    assert_cancelled_seat_plan_read(&runtime, project, worker).await;
    assert!(
        runtime
            .submit(RuntimeCommand::CreatePod(CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod: hull_core::PodId::new(),
                name: "Caller-claimed lead pod".into(),
                actor: Actor::Seat(lead),
            }))
            .await
            .is_err()
    );
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Try team management as a worker".into(),
            queue_item: QueueItemId::new(),
            owner: worker,
        })
        .await
        .unwrap();
    *observed_runtime.lock().unwrap() = Some(runtime.clone());

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            worker,
            MessageId::new(),
            "Create a pod",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!saw_team_schema.load(Ordering::SeqCst));
    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert!(saw_denied_result.load(Ordering::SeqCst));
    assert_eq!(
        runtime.project_roster(project, 20).await.unwrap().pods,
        Vec::new()
    );
}



async fn assert_cancelled_seat_plan_read(runtime: &Runtime, project: ProjectId, worker: SeatId) {
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let call = ToolCall::new(
        ToolCallId::new(),
        "project.read_seat_plan",
        serde_json::json!({"seat_id": worker.to_string()}),
    )
    .unwrap();
    assert!(matches!(
        crate::team_composition::read_project_seat_plan(
            runtime,
            project,
            worker,
            RunId::new(),
            hull_core::Generation::FIRST,
            &call,
            cancellation,
        )
        .await,
        ToolOutcome::Cancelled
    ));
}




