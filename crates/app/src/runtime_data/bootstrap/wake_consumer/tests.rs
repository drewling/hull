use super::*;
use crate::shell::runtime_data::bootstrap::{RuntimeProjectData, WorkStartPlan};
use futures_util::stream;
use hull_core::{
    AttemptId, ContentBlock, ContentHash, Message, MessageId, ProjectRelativePath, ProviderCallId,
    Role, RunId, RunState, Scope, SeatId, SourceRevision, TaskId,
};
use hull_runtime::{
    Capability, CapabilityAvailability, CapabilityRequirements, ConfiguredRouteSummary,
    CreateWorkInput, CredentialRef, HostProviderRouteSettings, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRegistration, ProviderRequest,
    ProviderStream, Route, RouteCapabilities, RouteId, RuntimeCommand, ShutdownMode, Store,
    host_config::host_tool_registrations,
};
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct LeadDelegationProvider {
    calls: AtomicUsize,
    call_ids: [Uuid; 2],
    worker: SeatId,
    offered_tools: Arc<Mutex<Vec<String>>>,
    received_instructions: mpsc::UnboundedSender<String>,
}

impl Provider for LeadDelegationProvider {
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
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        if turn == 0 {
            *self.offered_tools.lock().unwrap() = request
                .tools()
                .iter()
                .map(|tool| tool.name.clone())
                .collect();
        }
        let events = match turn {
            0 => self.delegation_events(),
            1 => vec![
                Ok(ProviderEvent::TextDelta(
                    "The lead created two assignments.".into(),
                )),
                Ok(ProviderEvent::Completed),
            ],
            _ => {
                let instruction = request
                    .messages()
                    .iter()
                    .filter(|message| message.role() == Role::User)
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                    .next_back()
                    .unwrap_or_default();
                let _ = self.received_instructions.send(instruction.clone());
                vec![
                    Ok(ProviderEvent::TextDelta(format!(
                        "Receiver completed: {instruction}"
                    ))),
                    Ok(ProviderEvent::Completed),
                ]
            }
        };
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

impl LeadDelegationProvider {
    fn delegation_events(&self) -> Vec<Result<ProviderEvent, ProviderError>> {
        let mut events = Vec::new();
        for (index, (call_id, instruction)) in self
            .call_ids
            .iter()
            .zip([
                "Inspect the bounded delivery path and report its result.",
                "Inspect retry behavior and report its result.",
            ])
            .enumerate()
        {
            let provider_index = u32::try_from(index).expect("two fixture calls fit in u32");
            let provider_call_id = ProviderCallId::new(call_id.to_string())
                .expect("UUID string is a valid provider call ID");
            let name = "project.delegate_work".to_owned();
            let arguments = json!({
                "title": format!("Delegated check {}", index + 1),
                "outcome": "Return a concise result to the lead",
                "done_condition": "The authored instruction appears in a completed receiver result",
                "instruction": instruction,
                "owner": self.worker.to_string(),
                "mission": null,
                "slice": null
            });
            events.push(Ok(ProviderEvent::ToolCallStarted {
                index: provider_index,
                provider_call_id: provider_call_id.clone(),
                name: name.clone(),
            }));
            events.push(Ok(ProviderEvent::ToolCallArgumentsDelta {
                index: provider_index,
                fragment: serde_json::to_string(&arguments).expect("fixture arguments serialize"),
            }));
            events.push(Ok(ProviderEvent::ToolCallComplete {
                index: provider_index,
                provider_call_id,
                name,
                arguments,
            }));
        }
        events.push(Ok(ProviderEvent::Completed));
        events
    }
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This acceptance flow verifies lead tool admission, atomic work and wake creation, paged host dispatch, and completed receiver output together."
)]
async fn host_consumer_pages_and_executes_lead_delegations() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let project_root = temp.path().join("project");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&project_root).unwrap();

    let project = hull_core::ProjectId::new();
    let worker = SeatId::new();
    let call_ids = [Uuid::now_v7(), Uuid::now_v7()];
    let provider_id = ProviderId::from("lead-wake-provider");
    let route_id = RouteId::from("lead-wake-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
        Some(CredentialRef::from("fixture-credential")),
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let (received_instructions, mut instruction_rx) = mpsc::unbounded_channel();
    let offered_tools = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(LeadDelegationProvider {
        calls: AtomicUsize::new(0),
        call_ids,
        worker,
        offered_tools: offered_tools.clone(),
        received_instructions,
    });
    let runtime = Runtime::new_with_tools(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Lead delegation fixture".into(),
            adapter: provider,
        }],
        host_tool_registrations(project, &project_root, &data_dir),
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Lead wake acceptance".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: worker,
            name: "Receiver".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .expect("new project has a designated lead");

    let mut data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio::runtime::Handle::current(),
        project,
        "Lead wake acceptance",
    );
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/lead-wake.json").unwrap(),
        ContentHash::sha256(b"lead wake test route"),
    );
    data.route_settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_source: Some(route_source.clone()),
        request_defaults: vec![(
            route_id.clone(),
            hull_runtime::ProviderRequestDefaults::default(),
        )],
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id.clone(),
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            has_credential_metadata: true,
        }],
    };

    let lead_task = TaskId::new();
    let started = data
        .start_work(WorkStartPlan {
            create: CreateWorkInput {
                command_id: CommandId::new(),
                task: lead_task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Delegate receiver checks".into(),
                outcome: "Both delegated checks have returned results".into(),
                done_condition: "The lead has dispatched both checks".into(),
                first_obligation: hull_core::QueueItemId::new(),
                owner: lead,
                source_revision: None,
            },
            seat_request_id: CommandId::new(),
            explicit_seat: Some(lead),
            authored_message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Delegate two independent checks to the receiver seat.".into(),
                }],
            ),
            pin_command: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            generate_command: CommandId::new(),
        })
        .await
        .unwrap();
    started.completion.await.unwrap().unwrap();
    assert!(
        offered_tools
            .lock()
            .unwrap()
            .iter()
            .any(|tool| tool == "project.delegate_work")
    );

    let (stopped_tx, mut stopped_rx) = oneshot::channel();
    stopped_tx.send(()).unwrap();
    let (stopped, stopped_report) = scan_due_wakes(
        &runtime,
        project,
        "app-wake-acceptance",
        route_id.clone(),
        route_source.clone(),
        Some(hull_runtime::ProviderRequestDefaults::default()),
        runtime.scheduler_now().unwrap(),
        1,
        &mut stopped_rx,
    )
    .await
    .unwrap();
    assert_eq!(stopped, ScanOutcome::Stopping);
    assert_eq!(stopped_report.receipts, Vec::<CommitReceipt>::new());
    assert!(instruction_rx.try_recv().is_err());
    let (stop_tx, mut stop_rx) = oneshot::channel();
    let scan_now = runtime.scheduler_now().unwrap();
    let (outcome, report) = scan_due_wakes(
        &runtime,
        project,
        "app-wake-acceptance",
        route_id,
        route_source,
        Some(hull_runtime::ProviderRequestDefaults::default()),
        scan_now,
        1,
        &mut stop_rx,
    )
    .await
    .unwrap();
    assert_eq!(outcome, ScanOutcome::Complete);
    assert_eq!(
        report.receipts.len(),
        2,
        "both one-item pages were dispatched"
    );
    drop(stop_tx);

    let received = [
        instruction_rx.recv().await.unwrap(),
        instruction_rx.recv().await.unwrap(),
    ];
    let expected_instructions = [
        "Inspect the bounded delivery path and report its result.",
        "Inspect retry behavior and report its result.",
    ];
    for instruction in expected_instructions {
        assert!(received.iter().any(|received| received == instruction));
    }

    let events = runtime
        .events_after(project, hull_core::EventCursor::ZERO)
        .await
        .unwrap();
    let delegated_tasks = events
        .events
        .iter()
        .filter_map(|event| match &event.event {
            hull_core::DomainEvent::QueueItemCreated { task, owner, .. } if *owner == worker => {
                Some(*task)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        delegated_tasks.len(),
        2,
        "lead creates two worker assignments"
    );
    let receipt_tasks = report
        .receipts
        .iter()
        .filter_map(|receipt| receipt.task)
        .collect::<Vec<_>>();
    for task in &delegated_tasks {
        assert!(
            receipt_tasks.contains(task),
            "missing receiver receipt for {task}; delegated tasks: {delegated_tasks:?}; receipts: {:#?}",
            report.receipts
        );
    }

    let history = runtime.wake_history(project, 16).await.unwrap();
    for task in &delegated_tasks {
        assert!(
            history
                .iter()
                .any(|wake| wake.task == *task && wake.target == worker)
        );
    }
    let startup = runtime.startup_snapshot(project, 500).await.unwrap();
    for task in delegated_tasks {
        let run = startup
            .runs
            .iter()
            .find(|run| run.context.task == task && run.state == RunState::Completed)
            .expect("receiver run completes for the delegated task");
        let transcript = runtime
            .transcript_content_page(project, run.context.run, None, 50, 64 * 1024)
            .await
            .unwrap();
        let transcript_text = format!("{:?}", transcript.blocks);
        assert!(transcript_text.contains("Receiver completed:"));
        assert!(
            expected_instructions
                .iter()
                .any(|instruction| transcript_text.contains(instruction))
        );
    }

    drop(data);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
