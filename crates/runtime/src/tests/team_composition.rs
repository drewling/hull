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
    finish_after: usize,
    runtime: Arc<Mutex<Option<Runtime>>>,
    observations: Arc<Mutex<Vec<TeamSnapshot>>>,
    project: ProjectId,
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
        let project = self.project;
        let runtime = self.runtime.clone();
        let observations = self.observations.clone();
        let saw_tool_result = self.saw_tool_result.clone();
        let saw_denied_result = self.saw_denied_result.clone();
        let saw_team_schema = self.saw_team_schema.clone();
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

fn tool_response(
    invocation: usize,
    seat: SeatId,
    request: &ProviderRequest,
) -> Result<ProviderStream, ProviderError> {
    let pod_ids = created_pod_ids(request);
    let worker_turn = invocation == 0
        && !request
            .tools()
            .iter()
            .any(|tool| tool.name == "project.delegate_work");
    let (name, arguments) = if worker_turn {
        (
            "project.delegate_work",
            serde_json::json!({
                "title": "Unauthorized assignment",
                "outcome": "A worker result",
                "done_condition": "A result is returned",
                "instruction": "Please inspect this project",
                "owner": seat.to_string(),
                "mission": null,
                "slice": null
            }),
        )
    } else {
        match invocation {
            0 => (
                "project.create_pod",
                serde_json::json!({"name": "Builders"}),
            ),
            1 => (
                "project.rename_pod",
                serde_json::json!({"pod": pod_ids[0], "name": "Platform"}),
            ),
            2 => (
                "project.create_pod",
                serde_json::json!({"name": "Reviewers"}),
            ),
            3 => (
                "project.set_seat_pod",
                serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[0]}),
            ),
            4 => (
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
    ]
}

#[tokio::test]
async fn designated_lead_can_create_rename_and_assign_project_pods() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let saw_denied_result = Arc::new(AtomicBool::new(false));
    let saw_team_schema = Arc::new(AtomicBool::new(false));
    let observed_runtime = Arc::new(Mutex::new(None));
    let observations = Arc::new(Mutex::new(Vec::new()));
    let run = RunId::new();
    let provider = Arc::new(TeamCompositionProvider {
        calls: provider_calls.clone(),
        saw_tool_result: saw_tool_result.clone(),
        saw_denied_result,
        saw_team_schema: saw_team_schema.clone(),
        finish_after: 6,
        runtime: observed_runtime.clone(),
        observations: observations.clone(),
        project,
        seat,
    });
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Team composition")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, seat)
        .unwrap();
    drop(store);
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), team_tools(project));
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

    *observed_runtime.lock().unwrap() = Some(runtime.clone());

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Create two pods, rename the first, move me between them, then unassign me",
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
        ["Platform", "Reviewers"]
    );
    assert_eq!(roster.seats[0].pod, None);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 7);
    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert!(saw_team_schema.load(Ordering::SeqCst));

    assert_team_snapshots_preserve_runtime_ownership(&observations, seat);
    verify_team_composition_replay_and_reopen(
        root.path(),
        runtime,
        provider,
        observed_runtime,
        project,
        seat,
        roster,
    )
    .await;
}

#[tokio::test]
async fn worker_cannot_dispatch_structural_team_tools() {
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
        finish_after: 1,
        runtime: observed_runtime.clone(),
        observations,
        project,
        seat: worker,
    });
    let runtime = test_runtime_with_tools(root.path(), provider, team_tools(project));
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

fn assert_team_snapshots_preserve_runtime_ownership(
    observations: &Mutex<Vec<TeamSnapshot>>,
    seat: SeatId,
) {
    let observations = observations.lock().unwrap();
    assert_eq!(observations.len(), 7);
    let (expected_owners, expected_leases, expected_lifecycle) = &observations[0];
    assert_eq!(expected_owners.len(), 1);
    assert_eq!(expected_owners[0].seat, seat);
    assert!(expected_leases.iter().any(|lease| lease.fence.seat == seat));
    assert!(observations.iter().all(|(owners, leases, lifecycle)| {
        owners == expected_owners && leases == expected_leases && lifecycle == expected_lifecycle
    }));
}

async fn verify_team_composition_replay_and_reopen(
    root: &Path,
    runtime: Runtime,
    provider: Arc<TeamCompositionProvider>,
    observed_runtime: Arc<Mutex<Option<Runtime>>>,
    project: ProjectId,
    seat: SeatId,
    roster: hull_store::ProjectRoster,
) {
    let builders = &roster.pods[0];
    // Replaying the tool's command identity directly at Store verifies its durable receipt.
    let replay_create = || CreatePodInput {
        command_id: CommandId::from_uuid(builders.id.as_uuid()),
        project,
        pod: builders.id,
        name: "Builders".to_owned(),
        actor: Actor::Seat(seat),
    };
    assert_eq!(
        runtime
            .project_roster(project, 20)
            .await
            .unwrap()
            .pods
            .len(),
        2
    );

    *observed_runtime.lock().unwrap() = None;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let store = Store::open(root.join("store.sqlite")).unwrap();
    let original_receipt = store.create_pod(replay_create()).unwrap();
    let replayed_receipt = store.create_pod(replay_create()).unwrap();
    assert_eq!(original_receipt, replayed_receipt);
    drop(store);

    let reopened = test_runtime_with_tools(root, provider, team_tools(project));
    let persisted = reopened.project_roster(project, 20).await.unwrap();
    assert_eq!(persisted.pods, roster.pods);
    assert_eq!(persisted.seats[0].pod, None);
    assert_eq!(
        reopened
            .project_roster(project, 20)
            .await
            .unwrap()
            .pods
            .len(),
        2
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
