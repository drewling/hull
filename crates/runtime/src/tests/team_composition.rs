use super::*;

type TeamSnapshot = (
    Vec<hull_core::OwnerFence>,
    Vec<hull_store::OwnerLease>,
    Vec<hull_store::SeatLifecycleRecord>,
);

struct TeamCompositionProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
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

            if invocation >= 5 {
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
        ToolRegistration::project_set_seat_pod(project),
    ]
}

#[tokio::test]
async fn agent_can_create_pods_move_a_seat_and_leave_it_ungrouped() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let observed_runtime = Arc::new(Mutex::new(None));
    let observations = Arc::new(Mutex::new(Vec::new()));
    let run = RunId::new();
    let provider = Arc::new(TeamCompositionProvider {
        calls: provider_calls.clone(),
        saw_tool_result: saw_tool_result.clone(),
        runtime: observed_runtime.clone(),
        observations: observations.clone(),
        project,
        seat,
    });
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), team_tools(project));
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

fn assert_team_snapshots_preserve_runtime_ownership(
    observations: &Mutex<Vec<TeamSnapshot>>,
    seat: SeatId,
) {
    let observations = observations.lock().unwrap();
    assert_eq!(observations.len(), 6);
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
    // The agent tool derives both identities from the same call UUID, so this resubmits its command.
    let replay_create = || {
        RuntimeCommand::CreatePod(CreatePodInput {
            command_id: CommandId::from_uuid(builders.id.as_uuid()),
            project,
            pod: builders.id,
            name: builders.name.clone(),
            actor: Actor::Seat(seat),
        })
    };
    let original_receipt = runtime.submit(replay_create()).await.unwrap();
    let replayed_receipt = runtime.submit(replay_create()).await.unwrap();
    assert_eq!(original_receipt, replayed_receipt);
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

    let reopened = test_runtime_with_tools(root, provider, team_tools(project));
    let persisted = reopened.project_roster(project, 20).await.unwrap();
    assert_eq!(persisted.pods, roster.pods);
    assert_eq!(persisted.seats[0].pod, None);
    let reopened_receipt = reopened.submit(replay_create()).await.unwrap();
    assert_eq!(reopened_receipt, original_receipt);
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
