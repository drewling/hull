use super::*;
use crate::{
    Capability, HostProviderRouteSettings, Provider, ProviderError, ProviderFuture,
    ProviderRegistration, ProviderStream, Route, RouteCapabilities,
};
use futures_util::{StreamExt, stream};
use hull_providers::{CapabilityAvailability, ProviderId, RouteId};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use tokio::sync::broadcast;

struct FailingProvider(Arc<AtomicUsize>);

struct StreamingProvider {
    calls: Arc<AtomicUsize>,
    wait_after_delta: bool,
    fail_after_delta: bool,
}

struct ScriptedToolProvider {
    calls: Arc<AtomicUsize>,
    tools: Arc<Mutex<Vec<ToolSchema>>>,
    events: Vec<ProviderEvent>,
    project_events: Option<Vec<ProviderEvent>>,
}

fn configured_runtime(directory: &tempfile::TempDir, provider: Arc<dyn Provider>) -> Runtime {
    let route_id = RouteId::from("host-stream-test");
    let runtime = Runtime::new(
        hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            ProviderId::from("host-stream-provider"),
            "https://provider.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("host-stream-provider"),
            name: "Host stream fixture".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_id),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

fn tool_capable_runtime(directory: &tempfile::TempDir, provider: Arc<dyn Provider>) -> Runtime {
    let route_id = RouteId::from("host-delegation-test");
    let runtime = Runtime::new(
        hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            ProviderId::from("host-delegation-provider"),
            "https://provider.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming, Capability::ToolCalls]
                    .into_iter()
                    .collect(),
            },
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("host-delegation-provider"),
            name: "Host delegation fixture".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_id),
            route_source: Some(hull_core::SourceRevision::new(
                hull_core::ProjectRelativePath::new("routes/host.toml").unwrap(),
                hull_core::ContentHash::sha256(b"host route"),
            )),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

#[tokio::test]
async fn host_turn_read_waits_for_previously_tracked_store_workers() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let workers = runtime.inner.store_workers.clone();
    let worker = tokio::spawn(async move {
        workers
            .track(move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok::<(), RuntimeError>(())
            })
            .await
    });
    started_rx.await.unwrap();

    let command_id = CommandId::new();
    let read = runtime.host_conversation_turn_after_store_idle(command_id);
    tokio::pin!(read);
    let early_read = tokio::select! {
        result = &mut read => Some(result),
        () = tokio::time::sleep(std::time::Duration::from_millis(20)) => None,
    };
    release_tx.send(()).unwrap();
    worker.await.unwrap().unwrap();
    assert!(
        early_read.is_none(),
        "read returned before Store worker drained"
    );
    assert!(read.await.unwrap().is_none());
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

impl Provider for StreamingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let events = if self.fail_after_delta {
            vec![
                Ok(ProviderEvent::TextDelta("partial".into())),
                Err(ProviderError::Cancelled),
            ]
        } else if self.wait_after_delta {
            vec![Ok(ProviderEvent::TextDelta("partial".into()))]
        } else {
            vec![
                Ok(ProviderEvent::TextDelta("Hello".into())),
                Ok(ProviderEvent::TextDelta(" world".into())),
                Ok(ProviderEvent::Completed),
            ]
        };
        let wait_after_delta = self.wait_after_delta;
        Box::pin(async move {
            let stream: ProviderStream = if wait_after_delta {
                Box::pin(
                    stream::iter(events)
                        .chain(stream::pending::<Result<ProviderEvent, ProviderError>>()),
                )
            } else {
                Box::pin(stream::iter(events))
            };
            Ok(stream)
        })
    }
}

impl Provider for ScriptedToolProvider {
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
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            *self.tools.lock().unwrap() = request.tools().to_vec();
        }
        let events = if call == 0 {
            self.events.clone()
        } else {
            self.project_events
                .clone()
                .unwrap_or_else(|| self.events.clone())
        }
        .into_iter()
        .map(Ok)
        .collect::<Vec<_>>();
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

fn delegate_tool_events(include_clarification: bool, project: Option<&str>) -> Vec<ProviderEvent> {
    let mut arguments = serde_json::json!({ "title": "Review release readiness" });
    if let Some(project) = project {
        arguments["project"] = serde_json::Value::String(project.to_owned());
    }
    let mut events = Vec::new();
    if include_clarification {
        events.push(ProviderEvent::TextDelta(
            "Which project do you mean?".into(),
        ));
    }
    events.extend([
        ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: ProviderCallId::new("host-delegation-call").unwrap(),
            name: HOST_DELEGATION_TOOL_NAME.into(),
        },
        ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: arguments.to_string(),
        },
        ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id: ProviderCallId::new("host-delegation-call").unwrap(),
            name: HOST_DELEGATION_TOOL_NAME.into(),
            arguments,
        },
        ProviderEvent::Completed,
    ]);
    events
}

fn host_tool_events(name: &str, arguments: serde_json::Value) -> Vec<ProviderEvent> {
    let call_id = "host-project-read-call";
    vec![
        ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: ProviderCallId::new(call_id).unwrap(),
            name: name.into(),
        },
        ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: arguments.to_string(),
        },
        ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id: ProviderCallId::new(call_id).unwrap(),
            name: name.into(),
            arguments,
        },
        ProviderEvent::Completed,
    ]
}

fn host_delegation_fixture(
    directory: &tempfile::TempDir,
    events: Vec<ProviderEvent>,
) -> (Runtime, Arc<AtomicUsize>, Arc<Mutex<Vec<ToolSchema>>>) {
    host_delegation_fixture_with_project_events(directory, events, None)
}

fn host_delegation_fixture_with_project_events(
    directory: &tempfile::TempDir,
    events: Vec<ProviderEvent>,
    project_events: Option<Vec<ProviderEvent>>,
) -> (Runtime, Arc<AtomicUsize>, Arc<Mutex<Vec<ToolSchema>>>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tools = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(ScriptedToolProvider {
        calls: calls.clone(),
        tools: tools.clone(),
        events,
        project_events,
    });
    (tool_capable_runtime(directory, provider), calls, tools)
}

#[test]
fn host_project_tool_schemas_are_supported_and_reject_invalid_arguments() {
    let schemas = host_project_tool_schemas();
    assert_eq!(schemas.len(), 4);
    assert!(
        schemas
            .iter()
            .all(|schema| crate::tool_schema::supported_host_tool_schema(&schema.schema))
    );
    let schema = host_delegation_tool_schema();
    assert!(crate::tool_schema::tool_arguments_match(
        &schema.schema,
        &serde_json::json!({
            "project": "Atlas",
            "title": "Review release readiness"
        })
    ));
    assert!(crate::tool_schema::tool_arguments_match(
        &schema.schema,
        &serde_json::json!({ "title": "Review release readiness" })
    ));
    assert!(!crate::tool_schema::tool_arguments_match(
        &schema.schema,
        &serde_json::json!({
            "project": "Atlas",
            "title": "Review release readiness",
            "extra": true
        })
    ));
    assert!(!crate::tool_schema::tool_arguments_match(
        &schema.schema,
        &serde_json::json!({ "project": "Atlas", "title": "" })
    ));
}

#[tokio::test]
async fn host_project_listing_marks_ambiguous_short_names_and_requires_a_literal_match() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .create_project(
            CommandId::new(),
            hull_core::ProjectId::new(),
            "Atlas Workspace",
        )
        .unwrap();
    store
        .create_project(
            CommandId::new(),
            hull_core::ProjectId::new(),
            "Birch Project",
        )
        .unwrap();
    drop(store);

    let (runtime, _, _) = host_delegation_fixture(
        &directory,
        host_tool_events(HOST_PROJECT_LIST_TOOL_NAME, serde_json::json!({})),
    );
    let listing = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "List active projects".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(listing.state, HostConversationTurnState::Completed);
    let listing = listing.assistant_text.as_deref().unwrap();
    assert!(listing.contains("Atlas Project (short name Atlas is ambiguous; use the full name)"));
    assert!(listing.contains("Atlas Workspace (short name Atlas is ambiguous; use the full name)"));
    assert!(listing.contains("Birch Project (short name: Birch)"));
    assert!(
        runtime
            .resolve_host_project_target("Atlas", "Show me Atlas seats")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        runtime
            .resolve_host_project_target("Atlas Project", "Show me Atlas Project seats")
            .await
            .unwrap()
            .unwrap()
            .project,
        project
    );
    assert_eq!(
        runtime
            .resolve_host_project_target(
                "atlas project",
                "Ask the atlas project lead to review the release"
            )
            .await
            .unwrap()
            .unwrap()
            .project,
        project
    );
    assert!(
        runtime
            .resolve_host_project_target("atlas", "Show me atlas seats")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        runtime
            .resolve_host_project_target("Birch", "Show me project seats")
            .await
            .unwrap()
            .is_none()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_project_resolution_does_not_match_short_names_inside_hyphenated_names() {
    let directory = tempfile::tempdir().unwrap();
    let atlas_project = hull_core::ProjectId::new();
    let atlas_other_project = hull_core::ProjectId::new();
    let exact_atlas_project = hull_core::ProjectId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), atlas_project, "Atlas Project")
        .unwrap();
    store
        .create_project(CommandId::new(), atlas_other_project, "Atlas-Other Project")
        .unwrap();
    store
        .create_project(CommandId::new(), exact_atlas_project, "Atlas")
        .unwrap();
    drop(store);

    let (runtime, _, _) = host_delegation_fixture(&directory, Vec::new());
    let user_text = "Ask the Atlas-Other project lead to review the release";
    assert!(
        runtime
            .resolve_host_project_target("Atlas", user_text)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        runtime
            .resolve_host_project_target("Atlas-Other Project", user_text)
            .await
            .unwrap()
            .unwrap()
            .project,
        atlas_other_project
    );
    assert_eq!(
        runtime
            .resolve_host_project_target("Atlas", "Ask the Atlas Project lead to review release")
            .await
            .unwrap()
            .unwrap()
            .project,
        atlas_project
    );
    assert_eq!(
        runtime
            .resolve_host_project_target("Atlas", "Show me Atlas seats")
            .await
            .unwrap()
            .unwrap()
            .project,
        exact_atlas_project
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_project_read_tools_return_live_seats_and_active_work() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Birch Project")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "worker")
        .unwrap();
    drop(store);

    let (runtime, calls, _) = host_delegation_fixture_with_project_events(
        &directory,
        host_tool_events(
            HOST_PROJECT_SEATS_TOOL_NAME,
            serde_json::json!({ "project": "Birch" }),
        ),
        Some(host_tool_events(
            HOST_PROJECT_ACTIVE_WORK_TOOL_NAME,
            serde_json::json!({ "project": "Birch" }),
        )),
    );
    runtime
        .submit(crate::RuntimeCommand::CreateWork {
            input: crate::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: hull_core::Scope::new(project, None, None).unwrap(),
                title: "Review release readiness".into(),
                outcome: "A reviewed release plan".into(),
                done_condition: "The release plan is reviewed".into(),
                first_obligation: hull_core::QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let seats = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "List seats in Birch".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(seats.assistant_text.as_deref().unwrap().contains("Builder"));
    assert!(
        seats
            .assistant_text
            .as_deref()
            .unwrap()
            .contains("Birch Project")
    );

    let work = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "Show active work in Birch".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        work.assistant_text
            .as_deref()
            .unwrap()
            .contains("Review release readiness")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

async fn leave_missing_lead_history_input(
    runtime: &Runtime,
    directory: &tempfile::TempDir,
    project: hull_core::ProjectId,
    lead: hull_core::SeatId,
) {
    let task = hull_core::TaskId::new();
    runtime
        .submit(crate::RuntimeCommand::CreateWork {
            input: crate::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: hull_core::Scope::new(project, None, None).unwrap(),
                title: "Unrelated historical work".into(),
                outcome: "A separate result".into(),
                done_condition: "This work has run".into(),
                first_obligation: hull_core::QueueItemId::new(),
                owner: lead,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let artifact = runtime
        .write_work_execution_input_artifact(
            project,
            task,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Historical input".into(),
                }],
            )],
        )
        .await
        .unwrap();
    let artifact_path = artifact.path.clone();
    runtime
        .submit(crate::RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: hull_core::Actor::User,
            expected_revision: 0,
            input: artifact,
        })
        .await
        .unwrap();
    let run = hull_core::RunId::new();
    let scope = hull_core::Scope::new(project, None, None).unwrap();
    runtime
        .store_call(move |store| {
            store.begin_run(hull_core::RunContext::new(
                run,
                task,
                scope,
                lead,
                Vec::new(),
            ))?;
            Ok(())
        })
        .await
        .unwrap();
    std::fs::remove_file(
        directory
            .path()
            .join("artifacts")
            .join(artifact_path.as_str()),
    )
    .unwrap();
}

async fn complete_delegated_project_run(
    runtime: &Runtime,
    directory: &tempfile::TempDir,
    project: hull_core::ProjectId,
    lead: hull_core::SeatId,
    task: hull_core::TaskId,
) {
    let snapshot = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(snapshot) = runtime.work_snapshot(project, task, 8).await {
                break snapshot;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("host delegation should create project work");
    let artifact = snapshot
        .execution_input
        .as_ref()
        .expect("delegated work should pin its execution input")
        .artifact
        .clone();
    let bytes = std::fs::read(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
    )
    .unwrap();
    let input: crate::WorkExecutionInputV1 = serde_json::from_slice(&bytes).unwrap();
    runtime
        .generate_with_seat_model_selection(
            hull_core::RunId::new(),
            hull_core::AttemptId::new(),
            task,
            hull_core::Scope::new(project, None, None).unwrap(),
            lead,
            input.messages,
            Some(128),
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn host_delegation_returns_lead_reply_despite_unrelated_missing_input() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    let prior_command_id = CommandId::new();
    store
        .begin_host_conversation_turn(
            prior_command_id,
            "Could you ask the lead of Atlas Project to review release readiness?",
        )
        .unwrap();
    store
        .complete_host_conversation_turn(prior_command_id, "Should I go ahead?")
        .unwrap();
    drop(store);

    let (runtime, calls, registered_tools) = host_delegation_fixture_with_project_events(
        &directory,
        delegate_tool_events(false, None),
        Some(vec![
            ProviderEvent::TextDelta("Release readiness is sound.".into()),
            ProviderEvent::Completed,
        ]),
    );
    leave_missing_lead_history_input(&runtime, &directory, project, lead).await;
    let command_id = CommandId::new();
    let send_runtime = runtime.clone();
    let send = tokio::spawn(async move {
        send_runtime
            .send_host_conversation_message(
                command_id,
                "yeah go on".into(),
                CancellationToken::new(),
            )
            .await
    });
    let task = hull_core::TaskId::from_uuid(uuid::Uuid::new_v5(
        &command_id.as_uuid(),
        b"host-delegated-project-work",
    ));
    complete_delegated_project_run(&runtime, &directory, project, lead, task).await;
    let submission = send.await.unwrap().unwrap();

    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert!(
        submission
            .assistant_text
            .as_deref()
            .unwrap()
            .contains("Release readiness is sound.")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    {
        let tools = registered_tools.lock().unwrap();
        assert_eq!(tools.len(), 4);
        assert_eq!(tools[3].name, HOST_DELEGATION_TOOL_NAME);
        assert_eq!(tools[3].schema["properties"].as_object().unwrap().len(), 2);
    }

    let (snapshot, wakes) = runtime
        .store_call(move |store| {
            Ok((
                store.work_snapshot(
                    project,
                    hull_core::TaskId::from_uuid(uuid::Uuid::new_v5(
                        &command_id.as_uuid(),
                        b"host-delegated-project-work",
                    )),
                    8,
                )?,
                store.pending_wakes(project)?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(snapshot.title, "Review release readiness");
    assert_eq!(snapshot.obligations[0].owner, lead);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].target, lead);

    let artifact = snapshot.execution_input.unwrap().artifact;
    let bytes = std::fs::read(
        directory
            .path()
            .join("artifacts")
            .join(artifact.path.as_str()),
    )
    .unwrap();
    assert_eq!(
        hull_core::ContentHash::sha256(&bytes),
        artifact.content_hash
    );
    let input: crate::WorkExecutionInputV1 = serde_json::from_slice(&bytes).unwrap();
    let ContentBlock::Text { text } = &input.messages[0].content()[0] else {
        panic!("host-delegated execution input should preserve the user's request");
    };
    assert!(text.starts_with("Asked by Hull for Tayo:\n"));
    assert!(text.contains("yeah go on"));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_clarification_settles_turn_and_suppresses_later_tool_output() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    drop(store);

    let (runtime, calls, _) = host_delegation_fixture(
        &directory,
        delegate_tool_events(true, Some("Atlas Project")),
    );
    let command_id = CommandId::new();
    let text = "Please delegate a release review to Atlas Project.";
    let submission = runtime
        .send_host_conversation_message(command_id, text.into(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert_eq!(
        submission.assistant_text.as_deref(),
        Some("Which project do you mean?")
    );

    let replay = runtime
        .send_host_conversation_message(command_id, text.into(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(replay, submission);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        runtime
            .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
            .await
            .unwrap()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_tool_call_without_source_bound_project_asks_and_creates_no_work() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    drop(store);

    let (runtime, _, _) =
        host_delegation_fixture(&directory, delegate_tool_events(false, Some("Atlas")));
    let submission = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "Could you ask the project lead to review release readiness?".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert_eq!(
        submission.assistant_text.as_deref(),
        Some(HOST_DELEGATION_TARGET_FAILURE)
    );
    assert!(
        runtime
            .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
            .await
            .unwrap()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_tool_call_without_project_argument_is_ambiguous_when_multiple_projects_exist() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .create_project(CommandId::new(), hull_core::ProjectId::new(), "Borealis")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    drop(store);

    let (runtime, _, _) = host_delegation_fixture(&directory, delegate_tool_events(false, None));
    let submission = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "Could you ask the project lead to review release readiness?".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert_eq!(
        submission.assistant_text.as_deref(),
        Some(HOST_DELEGATION_TARGET_FAILURE)
    );
    assert!(
        runtime
            .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
            .await
            .unwrap()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_does_not_claim_delegation_when_provider_returns_text_only() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    drop(store);

    let events = vec![
        ProviderEvent::TextDelta("Done, I delegated the review.".into()),
        ProviderEvent::Completed,
    ];
    let (runtime, _, _) = host_delegation_fixture(&directory, events);
    let mut stream_events = runtime.subscribe_host_conversation();
    let submission = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "Please delegate a release review to Atlas Project.".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert_eq!(
        submission.assistant_text.as_deref(),
        Some(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE)
    );
    assert_eq!(
        stream_events.recv().await.unwrap().update,
        HostConversationStreamUpdate::TurnSettled(submission.clone())
    );
    assert!(matches!(
        stream_events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(
        runtime
            .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
            .await
            .unwrap()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn no_tool_route_sanitizes_false_delegation_claim_before_streaming() {
    let directory = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let lead = hull_core::SeatId::new();
    let store = hull_store::Store::open(directory.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Atlas Project")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    drop(store);

    let calls = Arc::new(AtomicUsize::new(0));
    let tools = Arc::new(Mutex::new(Vec::new()));
    let runtime = configured_runtime(
        &directory,
        Arc::new(ScriptedToolProvider {
            calls,
            tools: tools.clone(),
            events: vec![
                ProviderEvent::TextDelta("Done, I dele".into()),
                ProviderEvent::TextDelta("gated the review.".into()),
                ProviderEvent::Completed,
            ],
            project_events: None,
        }),
    );
    let mut stream_events = runtime.subscribe_host_conversation();
    let submission = runtime
        .send_host_conversation_message(
            CommandId::new(),
            "Please delegate a release review to Atlas Project.".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(submission.state, HostConversationTurnState::Completed);
    assert_eq!(
        submission.assistant_text.as_deref(),
        Some(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE)
    );
    assert!(tools.lock().unwrap().is_empty());
    assert_eq!(
        stream_events.recv().await.unwrap().update,
        HostConversationStreamUpdate::TextDelta(HOST_DELEGATION_UNVERIFIED_TEXT_FAILURE.into())
    );
    assert_eq!(
        stream_events.recv().await.unwrap().update,
        HostConversationStreamUpdate::TurnSettled(submission.clone())
    );
    assert!(matches!(
        stream_events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(
        runtime
            .store_call(move |store| { Ok(store.pending_wakes(project)?.is_empty()) })
            .await
            .unwrap()
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unconfigured_host_chat_retains_input_without_requiring_a_project() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .save_host_conversation_draft(1, "Keep my draft".into())
        .await
        .unwrap();
    let command = CommandId::new();
    let submission = runtime
        .send_host_conversation_message(command, "Keep my draft".into(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(submission.state, HostConversationTurnState::Failed);
    assert_eq!(submission.failure.as_deref(), Some(NO_PROVIDER_FAILURE));
    assert_eq!(
        runtime.host_conversation_history().await.unwrap(),
        vec![submission]
    );
    assert_eq!(
        runtime.host_conversation_draft().await.unwrap().text,
        "Keep my draft"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

impl Provider for FailingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(ProviderError::Transient) })
    }
}

#[tokio::test]
async fn ambiguous_host_provider_failure_is_uncertain_and_not_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let route_id = RouteId::from("host-failure-test");
    let route = Route::new(
        route_id.clone(),
        ProviderId::from("fixture"),
        "https://provider.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming].into_iter().collect(),
        },
    );
    let runtime = Runtime::new(
        hull_store::Store::open(directory.path().join("store.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("fixture"),
            name: "Fixture provider".into(),
            adapter: Arc::new(FailingProvider(calls.clone())),
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route_id),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let command_id = CommandId::new();
    let first = runtime
        .send_host_conversation_message(
            command_id,
            "Keep this message".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(first.state, HostConversationTurnState::Uncertain);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let replay = runtime
        .send_host_conversation_message(
            command_id,
            "Keep this message".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(replay.state, HostConversationTurnState::Uncertain);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_conversation_stream_orders_deltas_and_replay_emits_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = configured_runtime(
        &directory,
        Arc::new(StreamingProvider {
            calls: calls.clone(),
            wait_after_delta: false,
            fail_after_delta: false,
        }),
    );
    let command_id = CommandId::new();
    let mut events = runtime.subscribe_host_conversation();

    let submitted = runtime
        .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(submitted.assistant_text.as_deref(), Some("Hello world"));

    let text = events.recv().await.unwrap();
    let terminal = events.recv().await.unwrap();
    assert_eq!([text.command_id, terminal.command_id], [command_id; 2]);
    assert_eq!(
        text.update,
        HostConversationStreamUpdate::TextDelta("Hello world".into())
    );
    assert_eq!(
        terminal.update,
        HostConversationStreamUpdate::TurnSettled(submitted.clone())
    );
    assert_eq!(
        runtime.host_conversation_history().await.unwrap(),
        vec![submitted.clone()],
        "the durable turn is authoritative"
    );

    let replay = runtime
        .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(replay, submitted);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        events.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_host_stream_settles_with_durable_uncertainty() {
    let directory = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = configured_runtime(
        &directory,
        Arc::new(StreamingProvider {
            calls: calls.clone(),
            wait_after_delta: true,
            fail_after_delta: false,
        }),
    );
    let command_id = CommandId::new();
    let mut events = runtime.subscribe_host_conversation();
    let cancellation = CancellationToken::new();
    let send = {
        let runtime = runtime.clone();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            runtime
                .send_host_conversation_message(command_id, "hello".into(), cancellation)
                .await
        })
    };

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    cancellation.cancel();

    let submitted = send.await.unwrap().unwrap();
    assert_eq!(submitted.state, HostConversationTurnState::Uncertain);
    let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(terminal.command_id, command_id);
    assert_eq!(
        terminal.update,
        HostConversationStreamUpdate::TurnSettled(submitted.clone())
    );
    assert_eq!(
        runtime.host_conversation_history().await.unwrap(),
        vec![submitted]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pre_dispatch_cancellation_is_uncertain_without_claiming_provider_receipt() {
    let directory = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = configured_runtime(
        &directory,
        Arc::new(StreamingProvider {
            calls: calls.clone(),
            wait_after_delta: false,
            fail_after_delta: false,
        }),
    );
    let command_id = CommandId::new();
    let mut events = runtime.subscribe_host_conversation();
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    let submitted = runtime
        .send_host_conversation_message(command_id, "hello".into(), cancellation)
        .await
        .unwrap();

    assert_eq!(submitted.state, HostConversationTurnState::Uncertain);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        events.recv().await.unwrap().update,
        HostConversationStreamUpdate::TurnSettled(HostConversationTurn {
            state: HostConversationTurnState::Uncertain,
            ..
        })
    ));
    assert!(matches!(
        events.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_host_stream_does_not_publish_unfinished_text() {
    let directory = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = configured_runtime(
        &directory,
        Arc::new(StreamingProvider {
            calls: calls.clone(),
            wait_after_delta: false,
            fail_after_delta: true,
        }),
    );
    let command_id = CommandId::new();
    let mut events = runtime.subscribe_host_conversation();

    let submitted = runtime
        .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
        .await
        .unwrap();

    let terminal = events.recv().await.unwrap();
    assert_eq!(terminal.command_id, command_id);
    assert_eq!(submitted.state, HostConversationTurnState::Uncertain);
    assert_eq!(
        terminal.update,
        HostConversationStreamUpdate::TurnSettled(submitted)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn lagged_host_stream_reconciles_the_lost_terminal_from_history() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = configured_runtime(
        &directory,
        Arc::new(StreamingProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            wait_after_delta: false,
            fail_after_delta: false,
        }),
    );
    let command_id = CommandId::new();
    let mut events = runtime.subscribe_host_conversation();
    let submitted = runtime
        .send_host_conversation_message(command_id, "hello".into(), CancellationToken::new())
        .await
        .unwrap();
    for _ in 0..2 {
        events.recv().await.unwrap();
    }

    runtime.publish_host_conversation_update(
        command_id,
        HostConversationStreamUpdate::TurnSettled(submitted.clone()),
    );
    for _ in 0..crate::PROVISIONAL_CAPACITY {
        runtime.publish_host_conversation_update(
            CommandId::new(),
            HostConversationStreamUpdate::TextDelta("later update".into()),
        );
    }

    assert!(matches!(
        events.recv().await,
        Err(broadcast::error::RecvError::Lagged(missed)) if missed > 0
    ));
    assert_eq!(
        runtime.host_conversation_history().await.unwrap(),
        vec![submitted],
        "a lagged stream recovers from durable history, even when its terminal was overwritten"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
