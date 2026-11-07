use super::*;
use hull_core::{MissionId, SliceId};

#[path = "team_composition/create_seat_instructions.rs"]
mod create_seat_instructions;
#[path = "team_composition/lead_capabilities.rs"]
mod lead_capabilities;
#[path = "team_composition/roster_cursor.rs"]
mod roster_cursor;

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
    saw_operator_prompt: Arc<AtomicBool>,
    finish_after: usize,
    runtime: Arc<Mutex<Option<Runtime>>>,
    observations: Arc<Mutex<Vec<TeamSnapshot>>>,
    project: ProjectId,
    seat: SeatId,
    other_project_seat: Option<SeatId>,
    worker_lookup_missions: bool,
    worker_create_mission: bool,
    worker_create_seat: bool,
    create_seat_on_invocation: Option<usize>,
}

fn contains_operator_instructions(request: &ProviderRequest) -> bool {
    request.messages().iter().any(|message| {
        message.role() == hull_core::Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("project operator and staffing agent"))
            })
    })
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
        let saw_operator_prompt = self.saw_operator_prompt.clone();
        let other_project_seat = self.other_project_seat;
        let worker_lookup_missions = self.worker_lookup_missions;
        let worker_create_mission = self.worker_create_mission;
        let worker_create_seat = self.worker_create_seat;
        let create_seat_on_invocation = self.create_seat_on_invocation;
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
            if contains_operator_instructions(&request) {
                saw_operator_prompt.store(true, Ordering::SeqCst);
            }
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

            if request.tools().iter().any(|tool| {
                matches!(
                    tool.name.as_str(),
                    "project.create_pod"
                        | "project.rename_pod"
                        | "project.set_seat_pod"
                        | "project.delegate_work"
                        | "project.list_seats"
                        | "project.list_missions"
                        | "project.create_mission"
                        | "project.create_seat"
                        | "project.create_slice"
                        | "project.read_seat_plan"
                )
            }) {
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

            tool_response(
                invocation,
                seat,
                &request,
                worker_lookup_missions,
                worker_create_mission,
                worker_create_seat,
                create_seat_on_invocation,
            )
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

fn created_mission_id(request: &ProviderRequest) -> Option<String> {
    request
        .messages()
        .iter()
        .flat_map(hull_core::Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => content.iter().find_map(|block| match block {
                    ContentBlock::Text { text } => text
                        .strip_prefix("Created mission ")
                        .and_then(|text| text.strip_suffix('.'))
                        .map(str::to_owned),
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

#[allow(clippy::too_many_lines)]
fn tool_response(
    invocation: usize,
    seat: SeatId,
    request: &ProviderRequest,
    worker_lookup_missions: bool,
    worker_create_mission: bool,
    worker_create_seat: bool,
    create_seat_on_invocation: Option<usize>,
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
    let (name, arguments) = if create_seat_on_invocation == Some(invocation) {
        (
            "project.create_seat",
            serde_json::json!({
                "name": "Analyst",
                "instructions": "Inspect the queue and report readiness."
            }),
        )
    } else if listing_seats {
        ("project.list_seats", serde_json::json!({}))
    } else if worker_turn && worker_create_seat {
        (
            "project.create_seat",
            serde_json::json!({
                "name": "Worker-created",
                "instructions": "Do unauthorized work.",
                "role": "lead",
                "actor": "lead",
                "authority": "trusted_project_lead"
            }),
        )
    } else if worker_turn && worker_create_mission {
        (
            "project.create_mission",
            serde_json::json!({"name": "Worker mission"}),
        )
    } else if worker_turn && worker_lookup_missions {
        ("project.list_missions", serde_json::json!({}))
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
                "project.create_mission",
                serde_json::json!({
                    "name": "Roadmap",
                    "goal": "Ship the demo",
                    "done_condition": "The demo runs end to end"
                }),
            ),
            3 => {
                let Some(mission_id) = created_mission_id(request) else {
                    return Err(ProviderError::Transient);
                };
                (
                    "project.create_slice",
                    serde_json::json!({"mission_id": mission_id, "name": "Planning"}),
                )
            }
            4 => (
                "project.create_pod",
                serde_json::json!({"name": "Builders"}),
            ),
            5 => (
                "project.rename_pod",
                serde_json::json!({"pod": pod_ids[0], "name": "Platform"}),
            ),
            6 => (
                "project.create_pod",
                serde_json::json!({"name": "Reviewers"}),
            ),
            7 => (
                "project.set_seat_pod",
                serde_json::json!({"seat": seat.to_string(), "pod": pod_ids[0]}),
            ),
            8 => (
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
        ToolRegistration::project_create_seat(project),
        ToolRegistration::project_create_pod(project),
        ToolRegistration::project_rename_pod(project),
        ToolRegistration::project_set_seat_pod(project),
        ToolRegistration::project_delegate_work(project),
        ToolRegistration::project_list_seats(project),
        ToolRegistration::project_list_missions(project),
        ToolRegistration::project_create_mission(project),
        ToolRegistration::project_create_slice(project),
        ToolRegistration::project_read_seat_plan(project),
    ]
}

struct InstructionsPathProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    saw_path_schema: Arc<AtomicBool>,
    saw_invalid_command: Arc<AtomicBool>,
    instructions_path: String,
}

impl Provider for InstructionsPathProvider {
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
        let saw_tool_result = self.saw_tool_result.clone();
        let saw_path_schema = self.saw_path_schema.clone();
        let saw_invalid_command = self.saw_invalid_command.clone();
        let path = self.instructions_path.clone();
        Box::pin(async move {
            saw_path_schema.store(
                request.tools().iter().any(|tool| {
                    tool.name == "project.create_seat"
                        && tool.schema["properties"]["instructions_path"].is_object()
                }),
                Ordering::SeqCst,
            );
            if invocation > 0 {
                let saw_result = request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Success { .. } | ToolOutcome::Error { .. }))
                    })
                });
                let saw_error = request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_seat_command"))
                    })
                });
                saw_tool_result.store(saw_result, Ordering::SeqCst);
                saw_invalid_command.store(saw_error, Ordering::SeqCst);
                return Ok(text_response());
            }
            let name = "project.create_seat";
            let arguments = serde_json::json!({
                "name": "Path worker",
                "instructions_path": path
            });
            let provider_call_id = ProviderCallId::new("instructions-path-call")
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

async fn assert_project_mission_created(
    runtime: &Runtime,
    project: ProjectId,
    other_project: ProjectId,
) {
    let missions = runtime.project_mission_snapshot(project).await.unwrap();
    assert_eq!(missions.missions.len(), 1);
    assert_eq!(missions.missions[0].name, "Roadmap");
    assert_eq!(missions.missions[0].goal.as_deref(), Some("Ship the demo"));
    assert_eq!(
        missions.missions[0].done_condition.as_deref(),
        Some("The demo runs end to end")
    );
    assert_eq!(missions.missions[0].slices.len(), 1);
    assert_eq!(missions.missions[0].slices[0].name, "Planning");
    let ToolOutcome::Success { content } =
        crate::team_composition::list_project_missions(runtime, project, CancellationToken::new())
            .await
    else {
        panic!("mission list failed")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("missing mission list")
    };
    let tree: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(tree["missions"][0]["goal"], "Ship the demo");
    assert_eq!(
        tree["missions"][0]["done_condition"],
        "The demo runs end to end"
    );
    let other_missions = runtime
        .project_mission_snapshot(other_project)
        .await
        .unwrap();
    assert_eq!(other_missions.missions.len(), 0);
}

#[path = "team_composition/worker_authorization.rs"]
mod worker_authorization;

#[tokio::test]
async fn mission_lookup_returns_only_the_requested_project_tree() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let mission = MissionId::new();
    let slice = SliceId::new();
    for id in [project, other_project] {
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: id,
                name: "Project".into(),
                root: Some(root.path().to_path_buf()),
            })
            .await
            .unwrap();
    }
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: hull_store::CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "Mission".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSlice {
            input: hull_store::CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(mission), None).unwrap(),
                slice,
                name: "Slice".into(),
            },
        })
        .await
        .unwrap();
    let registration = ToolRegistration::project_create_mission(project);
    assert_eq!(registration.project_scope(), Some(project));
    assert_eq!(registration.backend.requires_project_lead(), Some(project));

    let registration = ToolRegistration::project_create_slice(project);
    assert_eq!(registration.schema().name, "project.create_slice");
    assert_eq!(registration.project_scope(), Some(project));
    assert_eq!(registration.backend.requires_project_lead(), Some(project));
    assert_eq!(
        registration.schema().schema["required"],
        serde_json::json!(["mission_id", "name"])
    );
    assert!(crate::tool_schema::tool_arguments_match(
        &registration.schema().schema,
        &serde_json::json!({"mission_id": mission.to_string(), "name": "New slice"})
    ));

    let registration = ToolRegistration::project_list_missions(project);
    assert_eq!(registration.project_scope(), Some(project));
    assert_eq!(registration.backend.requires_project_lead(), Some(project));
    let outcome =
        crate::team_composition::list_project_missions(&runtime, project, CancellationToken::new())
            .await;
    let ToolOutcome::Success { content } = outcome else {
        panic!("mission lookup failed")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("missing mission tree")
    };
    let tree: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(tree["missions"][0]["id"], mission.to_string());
    assert_eq!(tree["missions"][0]["slices"][0]["id"], slice.to_string());
    let empty = crate::team_composition::list_project_missions(
        &runtime,
        other_project,
        CancellationToken::new(),
    )
    .await;
    let ToolOutcome::Success { content } = empty else {
        panic!("empty lookup failed")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("missing empty tree")
    };
    let tree: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(tree["missions"], serde_json::json!([]));
}

async fn assert_team_composition_outputs(
    runtime: &Runtime,
    project: ProjectId,
    provider_calls: &AtomicUsize,
    saw_tool_result: &AtomicBool,
    saw_team_schema: &AtomicBool,
    saw_project_roster: &AtomicBool,
    saw_plan_data: &AtomicBool,
) -> hull_store::ProjectRoster {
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
    assert_eq!(roster.seats.len(), 2);
    let analyst = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Analyst")
        .unwrap();
    let snapshot = runtime.snapshot(project).await.unwrap();
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.title == "Initial seat instructions")
        .unwrap();
    assert_eq!(task.queue_items.first().unwrap().owner, analyst.id);
    let input = runtime
        .task_execution_input(project, task.id)
        .await
        .unwrap();
    assert!(input.messages.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text == "Inspect the queue and report readiness."
            )
        })
    }));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 12);
    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert!(saw_team_schema.load(Ordering::SeqCst));
    assert!(saw_project_roster.load(Ordering::SeqCst));
    assert!(saw_plan_data.load(Ordering::SeqCst));
    roster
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

fn assert_team_snapshots_preserve_runtime_ownership(
    observations: &Mutex<Vec<TeamSnapshot>>,
    seat: SeatId,
) {
    let observations = observations.lock().unwrap();
    assert_eq!(observations.len(), 12);
    let (expected_owners, expected_leases, expected_lifecycle) = &observations[0];
    assert_eq!(expected_owners.len(), 1);
    assert_eq!(expected_owners[0].seat, seat);
    assert!(expected_leases.iter().any(|lease| lease.fence.seat == seat));
    assert!(
        observations[..11]
            .iter()
            .all(|(owners, leases, lifecycle)| {
                owners == expected_owners
                    && leases == expected_leases
                    && lifecycle == expected_lifecycle
            })
    );
    let (owners, leases, lifecycle) = observations.last().unwrap();
    assert_eq!(owners, expected_owners);
    assert_eq!(leases, expected_leases);
    assert_eq!(lifecycle.len(), expected_lifecycle.len() + 1);
    assert!(
        expected_lifecycle
            .iter()
            .all(|record| lifecycle.contains(record))
    );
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
    let mission_snapshot = reopened.project_mission_snapshot(project).await.unwrap();
    assert_eq!(
        mission_snapshot.missions[0].goal.as_deref(),
        Some("Ship the demo")
    );
    assert_eq!(
        mission_snapshot.missions[0].done_condition.as_deref(),
        Some("The demo runs end to end")
    );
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
