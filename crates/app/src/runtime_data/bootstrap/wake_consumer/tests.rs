use super::*;
use crate::shell::runtime_data::bootstrap::{ProjectSelection, RuntimeProjectData, WorkStartPlan};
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
    observed_tool_results: Arc<Mutex<String>>,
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
            1 => {
                *self.observed_tool_results.lock().unwrap() = format!("{:?}", request.messages());
                vec![
                    Ok(ProviderEvent::TextDelta(
                        "The lead created two assignments.".into(),
                    )),
                    Ok(ProviderEvent::Completed),
                ]
            }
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
        let read_call_id = ProviderCallId::new(Uuid::now_v7().to_string())
            .expect("UUID string is a valid provider call ID");
        let read_arguments = json!({"path": "marker.txt"});
        events.push(Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: read_call_id.clone(),
            name: "project.read_file".to_owned(),
        }));
        events.push(Ok(ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: serde_json::to_string(&read_arguments).expect("fixture arguments serialize"),
        }));
        events.push(Ok(ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id: read_call_id,
            name: "project.read_file".to_owned(),
            arguments: read_arguments,
        }));
        for (index, (call_id, instruction)) in self
            .call_ids
            .iter()
            .zip([
                "Inspect the bounded delivery path and report its result.",
                "Inspect retry behavior and report its result.",
            ])
            .enumerate()
        {
            let provider_index = u32::try_from(index + 1).expect("fixture calls fit in u32");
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

    std::fs::write(project_root.join("marker.txt"), "primary-root-only").unwrap();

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
    let observed_tool_results = Arc::new(Mutex::new(String::new()));
    let provider = Arc::new(LeadDelegationProvider {
        calls: AtomicUsize::new(0),
        call_ids,
        worker,
        offered_tools: offered_tools.clone(),
        observed_tool_results: observed_tool_results.clone(),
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
            provider_id: "fixture-provider".into(),
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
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
    assert!(
        observed_tool_results
            .lock()
            .unwrap()
            .contains("primary-root-only")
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

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This regression proves project loading, lead delegation, root-bound tools, and shared wake delivery remain scoped after selection changes."
)]
async fn opened_secondary_project_keeps_its_own_lead_and_wake_context() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let startup_root = temp.path().join("startup");
    let secondary_root = temp.path().join("secondary");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&startup_root).unwrap();
    std::fs::create_dir_all(&secondary_root).unwrap();
    std::fs::write(startup_root.join("marker.txt"), "startup-root-only").unwrap();
    std::fs::write(secondary_root.join("marker.txt"), "secondary-root-only").unwrap();

    let startup_project = hull_core::ProjectId::new();
    let secondary_project = hull_core::ProjectId::new();
    let worker = SeatId::new();
    let provider_id = ProviderId::from("secondary-lead-provider");
    let route_id = RouteId::from("secondary-lead-route");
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
    let observed_tool_results = Arc::new(Mutex::new(String::new()));
    let provider = Arc::new(LeadDelegationProvider {
        calls: AtomicUsize::new(0),
        call_ids: [Uuid::now_v7(), Uuid::now_v7()],
        worker,
        offered_tools: offered_tools.clone(),
        observed_tool_results: observed_tool_results.clone(),
        received_instructions,
    });
    let startup_runtime = Runtime::new_with_tools(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Secondary lead fixture".into(),
            adapter: provider,
        }],
        host_tool_registrations(startup_project, &startup_root, &data_dir),
    )
    .unwrap();
    startup_runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: startup_project,
            name: "Startup project".into(),
            root: Some(startup_root),
        })
        .await
        .unwrap();
    startup_runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: secondary_project,
            name: "Secondary project".into(),
            root: Some(secondary_root.clone()),
        })
        .await
        .unwrap();
    startup_runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: secondary_project,
            seat: worker,
            name: "Secondary receiver".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();

    let route_settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("routes/secondary-lead.json").unwrap(),
            ContentHash::sha256(b"secondary lead route"),
        )),
        request_defaults: vec![(
            route_id.clone(),
            hull_runtime::ProviderRequestDefaults::default(),
        )],
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id.clone(),
            provider_id: "fixture-provider".into(),
            model: "fixture-model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            has_credential_metadata: true,
        }],
    };
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        data_dir.clone(),
        startup_project,
        startup_runtime.clone(),
        route_settings.clone(),
    ));
    let secondary_context = contexts.ensure(secondary_project).await.unwrap();
    let lead = secondary_context
        .runtime
        .ensure_default_project_lead(secondary_project)
        .await
        .unwrap()
        .designation
        .seat
        .expect("secondary project has a designated lead");

    let mut startup_data = RuntimeProjectData::for_test(
        startup_runtime.clone(),
        tokio::runtime::Handle::current(),
        startup_project,
        "Startup project",
    );
    startup_data.project_contexts = contexts.clone();
    startup_data.route_settings = route_settings.clone();
    let secondary_data = startup_data.for_project(secondary_project, "Secondary project");
    assert!(
        secondary_data
            .load_project(ProjectSelection::new(secondary_project, CommandId::new()))
            .await
            .result
            .is_ok()
    );
    assert!(
        startup_data
            .load_project(ProjectSelection::new(startup_project, CommandId::new()))
            .await
            .result
            .is_ok()
    );
    assert_eq!(contexts.opened().await.len(), 2);

    let started = secondary_data
        .start_work(WorkStartPlan {
            create: CreateWorkInput {
                command_id: CommandId::new(),
                task: TaskId::new(),
                scope: Scope::new(secondary_project, None, None).unwrap(),
                title: "Delegate secondary checks".into(),
                outcome: "Both secondary assignments complete".into(),
                done_condition: "The receiver returned both results".into(),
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
                    text: "Read the project marker, then delegate two checks.".into(),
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
    let tool_results = observed_tool_results.lock().unwrap().clone();
    assert!(
        tool_results.contains("secondary-root-only"),
        "{tool_results}"
    );
    assert!(
        !tool_results.contains("startup-root-only"),
        "{tool_results}"
    );

    let (stop_tx, stop_rx) = oneshot::channel();
    let consumer = tokio::spawn(run(
        contexts.clone(),
        "secondary-project-acceptance".into(),
        stop_rx,
    ));
    let received = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        [instruction_rx.recv().await, instruction_rx.recv().await]
    })
    .await
    .expect("opened secondary project wakes are consumed")
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let _ = stop_tx.send(());
    consumer.await.unwrap();
    assert_eq!(received.len(), 2);

    let events = startup_runtime
        .events_after(secondary_project, hull_core::EventCursor::ZERO)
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
    assert_eq!(delegated_tasks.len(), 2);
    let history = startup_runtime
        .wake_history(secondary_project, 16)
        .await
        .unwrap();
    assert!(delegated_tasks.iter().all(|task| {
        history
            .iter()
            .any(|wake| wake.task == *task && wake.target == worker)
    }));
    let startup = startup_runtime
        .startup_snapshot(secondary_project, 500)
        .await
        .unwrap();
    for task in delegated_tasks {
        let run = startup
            .runs
            .iter()
            .find(|run| run.context.task == task && run.state == RunState::Completed)
            .expect("secondary receiver completed its delegated task");
        let transcript = startup_runtime
            .transcript_content_page(secondary_project, run.context.run, None, 50, 64 * 1024)
            .await
            .unwrap();
        assert!(format!("{:?}", transcript.blocks).contains("Receiver completed:"));
    }

    contexts.shutdown().await;
}
