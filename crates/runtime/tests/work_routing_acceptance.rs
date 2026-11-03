use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures_util::stream;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, BlockedWorkContext, BlockedWorkItem, CommandId,
    ContentBlock, ContentHash, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId,
    DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionResponsePayload, DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency,
    DecisionValue, DeliveryPolicy, Message, MessageId, ProjectId, ProjectRelativePath,
    ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
    ViewAvailability, WakeId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderEffort,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, WakeDispatchInput,
    WakeDispatchOutcome, WorkExecutionInputV1,
    cli::{self, CliCommand, parse_args},
    lifecycle::IdlePolicy,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput,
    DecisionInboxFilter, Store,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const PROVIDER_ID: &str = "slice05-acceptance-provider";
const ROUTE_ID: &str = "slice05-acceptance-route";
const FAKE_REPLY: &str = "Slice 05 fake provider completed the request";
type CapturedRequestOptions = (Option<ProviderEffort>, Option<u32>);
type CapturedRequests = Arc<Mutex<Vec<CapturedRequestOptions>>>;

#[test]
fn work_create_reports_when_the_app_holds_the_project_store() {
    let directory = TempDir::new().unwrap();
    let _app_store = Store::open(directory.path().join("hull.sqlite")).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["work", "create", "A task that must not start"])
        .env("HULL_DATA_DIR", directory.path())
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert_eq!(output.stdout.as_slice(), b"");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("work not started: the app holds this project; start it from the app"),
        "unexpected CLI error: {stderr}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn work_commands_report_queued_creation_and_status_from_binary() {
    let directory = TempDir::new().unwrap();
    let (runtime, project) = cli::open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "CLI acceptance seat".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = "work-cli-binary-acceptance".to_owned();
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            holder.clone(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            owner.fence,
            SourceRevision::new(
                ProjectRelativePath::new("seats/acceptance.toml").unwrap(),
                ContentHash::sha256(b"CLI acceptance seat configuration"),
            ),
            now,
            Some(now),
            IdlePolicy {
                enabled: true,
                idle_after: chrono::Duration::minutes(5),
            },
            100,
        )
        .await
        .unwrap();
    runtime
        .release_owner(project, owner.fence, holder)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let project_text = project.to_string();
    let seat_text = seat.to_string();

    let (created_stdout, created_json) = run_json_command(
        directory.path(),
        &[
            "work",
            "create",
            "--project",
            project_text.as_str(),
            "--seat",
            seat_text.as_str(),
            "A CLI acceptance task",
            "--json",
        ],
    );
    assert_eq!(created_json["status"], "queued");
    assert_eq!(created_json["run"], serde_json::Value::Null);
    assert_eq!(created_json["run_status"], "not_started");
    assert!(
        created_json["start_reason"]
            .as_str()
            .unwrap()
            .contains("no configured provider route")
    );
    assert_eq!(created_json["seat"], seat.to_string());
    eprintln!("hull work create output: {}", created_stdout.trim());

    let task = created_json["task"].as_str().unwrap();
    let (list_stdout, list_json) = run_json_command(
        directory.path(),
        &["work", "list", "--project", project_text.as_str(), "--json"],
    );
    assert!(
        list_json["works"]
            .as_array()
            .unwrap()
            .iter()
            .any(|work| { work["task"] == task && work["status"] == "queued" })
    );
    eprintln!("hull work list output: {}", list_stdout.trim());

    let (status_stdout, status_json) = run_json_command(
        directory.path(),
        &[
            "work",
            "status",
            task,
            "--project",
            project_text.as_str(),
            "--json",
        ],
    );
    assert_eq!(status_json["task"], task);
    assert_eq!(status_json["status"], "queued");
    assert_eq!(status_json["run"], serde_json::Value::Null);
    assert_eq!(status_json["run_status"], serde_json::Value::Null);
    eprintln!("hull work status output: {}", status_stdout.trim());
}

fn run_json_command(data_dir: &Path, args: &[&str]) -> (String, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(args)
        .env("HULL_DATA_DIR", data_dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "hull {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json = serde_json::from_str(&stdout).unwrap();
    (stdout, json)
}

struct AcceptanceProvider(Arc<AtomicUsize>, CapturedRequests);

struct AskUserProvider(Arc<AtomicUsize>);

impl Provider for AskUserProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        let has_ask_user = request
            .tools()
            .iter()
            .any(|schema| schema.name == "project.ask_user");
        Box::pin(async move {
            assert!(
                has_ask_user,
                "Runtime must expose its built-in Ask User tool"
            );
            if call == 0 {
                let provider_call_id = ProviderCallId::new("ask-user-generate-call").unwrap();
                let arguments = serde_json::json!({
                    "question": "Should the task continue?",
                    "options": ["Continue", "Stop"]
                });
                let fragment = serde_json::to_string(&arguments).unwrap();
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.ask_user".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.ask_user".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta(
                        "Continued after the user answered.".into(),
                    )),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

impl Provider for AcceptanceProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        self.1
            .lock()
            .unwrap()
            .push((request.effort(), request.max_output_tokens()));
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta(FAKE_REPLY.into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn route() -> Route {
    Route::new(
        RouteId::from(ROUTE_ID),
        ProviderId::from(PROVIDER_ID),
        "https://example.invalid",
        "slice05-acceptance-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

fn new_runtime(root: &Path, calls: &Arc<AtomicUsize>, requests: &CapturedRequests) -> Runtime {
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from(PROVIDER_ID),
            name: "Slice 05 fake provider".into(),
            adapter: Arc::new(AcceptanceProvider(calls.clone(), requests.clone())),
        }],
    )
    .unwrap()
}

fn artifact(project: ProjectId, relative: &str, bytes: &[u8]) -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/{relative}")).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".into()),
    }
}

fn persist_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) -> PathBuf {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises ad-hoc work creation and decision continuation through the Runtime facade in one disposable acceptance flow."
)]
async fn ad_hoc_work_and_decision_continuation_follow_runtime_flow() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = new_runtime(directory.path(), &calls, &requests);
    let project = ProjectId::new();
    let seat = SeatId::new();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Slice 05 disposable acceptance".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Acceptance builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let lifecycle_holder = "work-routing-acceptance".to_owned();
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            lifecycle_holder.clone(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            owner.fence,
            SourceRevision::new(
                ProjectRelativePath::new("seats/acceptance.toml").unwrap(),
                ContentHash::sha256(b"acceptance seat configuration"),
            ),
            now,
            Some(now),
            IdlePolicy {
                enabled: true,
                idle_after: chrono::Duration::minutes(5),
            },
            100,
        )
        .await
        .unwrap();
    runtime
        .release_owner(project, owner.fence, lifecycle_holder)
        .await
        .unwrap();

    // The current CLI's seat-send path creates and completes an ad-hoc task.
    // Host route defaults are loaded by the CLI and passed through Runtime to the fake provider.
    fs::write(
        directory.path().join("provider-routes.json"),
        format!(
            r#"{{"default_route":"{ROUTE_ID}","routes":[{{"id":"{ROUTE_ID}","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna","effort":"low","max_output_tokens":64}}]}}"#
        ),
    )
    .unwrap();
    let source = "Cargo.toml";
    let seat_text = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let request = parse_args(&[
        "seat".into(),
        seat_text.clone(),
        "send".into(),
        "--route".into(),
        ROUTE_ID.into(),
        "--source".into(),
        source.into(),
        "Build a small ad-hoc result".into(),
        "--json".into(),
    ])
    .unwrap();
    let snapshot = runtime.seat_view_snapshot(project, 8).await.unwrap();
    let seat_view = snapshot
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat has a known generation");
    };
    let ViewAvailability::Available(control_revision) = seat_view.delivery.control_revision else {
        panic!("new seat has a known control revision");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            generation,
            control_revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let create_work = parse_args(&[
        "work".into(),
        "create".into(),
        "--project".into(),
        serde_json::to_value(project)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned(),
        "A small queued task".into(),
    ])
    .unwrap();
    let queued = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &create_work.command,
    )
    .await
    .unwrap();
    assert_eq!(queued["status"], "completed");
    assert_eq!(queued["run_status"], "completed");
    assert_eq!(queued["seat"], serde_json::to_value(seat).unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let task = queued["task"].as_str().unwrap().to_owned();
    let status = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::WorkStatus {
            task,
            project: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(status["status"], "completed");
    assert_eq!(status["obligations"][0]["state"], "completed");
    assert_eq!(status["run"], queued["run"]);
    assert_eq!(status["run_status"], "completed");
    assert_eq!(status["outcome"], "A small queued task");
    let listed = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::WorkList { project: None },
    )
    .await
    .unwrap();
    assert!(listed["works"].as_array().unwrap().iter().any(|work| {
        work["task"] == queued["task"]
            && work["status"] == "completed"
            && work["run"] == queued["run"]
            && work["run_status"] == "completed"
    }));

    let ad_hoc = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap();
    assert_eq!(ad_hoc["completed"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        requests.lock().unwrap().as_slice(),
        &[
            (Some(ProviderEffort::Low), Some(64)),
            (Some(ProviderEffort::Low), Some(64)),
        ]
    );
    let transcript = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_text.clone(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains(FAKE_REPLY)
    );

    // The CLI answers a user-visible blocker in one command, committing the continuation wake.
    let decision_id = DecisionId::new();
    let option_id = DecisionOptionId::new();
    let requester_task = TaskId::new();
    let requester_obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task: requester_task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Ask the user".into(),
                outcome: "The user resolves the blocker".into(),
                done_condition: "The answer is routed back to the seat".into(),
                first_obligation: requester_obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let wake_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Continue the blocked task after the user answers.".into(),
        }],
    );
    let wake_input_bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![wake_message],
    })
    .unwrap();
    let mut wake_input = artifact(project, "work/continuation-input.json", &wake_input_bytes);
    wake_input.media_type = Some("application/json".into());
    persist_artifact(
        &directory.path().join("artifacts"),
        &wake_input,
        &wake_input_bytes,
    );
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task: requester_task,
            actor: Actor::User,
            expected_revision: 0,
            input: wake_input,
        })
        .await
        .unwrap();
    let decision_owner_name = "slice05-decision-acceptance".to_owned();
    let decision_owner = runtime
        .acquire_owner(
            project,
            seat,
            decision_owner_name.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task: requester_task,
            item: requester_obligation,
            expected_queue_version: 1,
            fence: decision_owner.fence,
            reason: Some("Waiting for the user's answer".into()),
        })
        .await
        .unwrap();
    let created_at = Timestamp::from_utc(chrono::Utc::now());
    let mut request = DecisionRequest {
        id: decision_id,
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at,
        origin: DecisionOrigin {
            task: Some(requester_task),
            obligation: Some(requester_obligation),
            requester: seat,
            requester_generation: decision_owner.fence.generation,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: created_at,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: created_at,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::ResolveBlock,
        question: "How should the seat continue?".into(),
        response_options: vec![DecisionOption {
            id: option_id,
            response: DecisionResponseKind::ResolveBlock,
            label: "Continue with the reviewed answer".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(requester_task),
            obligation: Some(requester_obligation),
            scope: request.scope,
            summary: "Resolve the blocked task".into(),
        }],
        summary: "One blocked obligation".into(),
    };
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            fence: decision_owner.fence,
            request,
        }))
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::AdvanceDecisionRoute(
            AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision: decision_id,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(seat),
                fence: Some(decision_owner.fence),
                user_override_reason: None,
            },
        ))
        .await
        .unwrap();
    runtime
        .release_owner(project, decision_owner.fence, decision_owner_name)
        .await
        .unwrap();

    let inbox = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Inbox,
    )
    .await
    .unwrap();
    assert_eq!(inbox["decisions"].as_array().unwrap().len(), 1);
    let answer = parse_args(&[
        "inbox".into(),
        "answer".into(),
        decision_id.to_string(),
        option_id.to_string(),
        "safe".into(),
        "--json".into(),
    ])
    .unwrap();
    let answered = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &answer.command,
    )
    .await
    .unwrap();
    assert_eq!(answered["answered"], true);
    let empty_inbox = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Inbox,
    )
    .await
    .unwrap();
    assert_eq!(empty_inbox["decisions"].as_array().unwrap().len(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].task, requester_task);
    assert_eq!(wakes[0].target, seat);

    fs::write(
        directory.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": ROUTE_ID,
            "routes": [{
                "id": ROUTE_ID,
                "provider_id": PROVIDER_ID,
                "provider": "openai",
                "endpoint": "https://api.openai.com/v1",
                "model": "slice05-acceptance-model"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let run_runtime = runtime.clone();
    let run_data_dir = directory.path().to_path_buf();
    let run = tokio::spawn(async move {
        cli::run_foreground(&run_runtime, project, &run_data_dir, None).await
    });
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            let pending = runtime
                .pending_wakes_due(project, Timestamp::now(), 8)
                .await
                .unwrap();
            if calls.load(Ordering::SeqCst) == 3 && pending.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("hull run should dispatch the committed continuation wake");
    run.abort();
    let _ = run.await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ask_user_generate_replay_records_one_decision_and_dispatches_one_continuation() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let provider_id = ProviderId::from("ask-user-generate-provider");
    let route_id = RouteId::from("ask-user-generate-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "ask-user-generate-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new(
        store.clone(),
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Ask User fake provider".into(),
            adapter: Arc::new(AskUserProvider(calls.clone())),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let project_root = directory.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Ask User Generate proof".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Proof worker".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Continue after an answer".into(),
                outcome: "The user answer is applied once".into(),
                done_condition: "One continuation run completes".into(),
                first_obligation: obligation,
                owner,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let input = WorkExecutionInputV1 {
        version: 1,
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Ask before continuing.".into(),
            }],
        )],
    };
    let input_bytes = serde_json::to_vec(&input).unwrap();
    let mut work_input = artifact(project, "work/continuation-input.json", &input_bytes);
    work_input.media_type = Some("application/json".into());
    persist_artifact(&artifacts, &work_input, &input_bytes);
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input: work_input,
        })
        .await
        .unwrap();

    let command_id = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let message_id = MessageId::new();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/ask-user-generate.toml").unwrap(),
        ContentHash::sha256(b"Ask User Generate route revision"),
    );
    let generate = || RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: route_id.clone(),
        route_source: route_source.clone(),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "Ask the user, then continue.".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    runtime.submit(generate()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = &inbox.decisions[0];
    let decision_id = decision.request.id;
    assert_eq!(decision.source_run, Some(run));
    assert_eq!(decision.request.origin.task, Some(task));
    let source_obligation = decision
        .request
        .origin
        .obligation
        .expect("Ask User must retain the work obligation that started Generate");
    let work = store.work_snapshot(project, task, 10).unwrap();
    let source = work
        .obligations
        .iter()
        .find(|item| item.id == source_obligation)
        .expect("the decision obligation must belong to the generated task");
    assert!(
        source
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| { reason.contains(&decision.request.id.to_string()) })
    );

    runtime.submit(generate()).await.unwrap();
    let replayed_inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(replayed_inbox.decisions.len(), 1);
    assert_eq!(replayed_inbox.decisions[0].request.id, decision_id);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let decision = &replayed_inbox.decisions[0].request;
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision: decision.id,
                expected_revision: decision.revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: decision.response_options[0].id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Continue".into()),
                },
                proposal: None,
                model_proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: Some(WakeId::new()),
        }))
        .await
        .unwrap();
    let answered_inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(
        answered_inbox.decisions,
        [] as [hull_core::DecisionSnapshot; 0]
    );

    let now = Timestamp::now();
    let wakes = runtime.pending_wakes_due(project, now, 10).await.unwrap();
    assert_eq!(wakes.len(), 1);
    let wake = wakes.into_iter().next().unwrap();
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "ask-user-generate-proof".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2)),
            route: Some(route_id),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake: dispatched, .. } if dispatched == wake.id
    ));
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap(),
        [] as [hull_runtime::WakeIntent; 0]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_answer_to_queue_less_ask_user_wakes_owner_and_continues() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let provider_id = ProviderId::from("ask-user-queue-less-provider");
    let route_id = RouteId::from("ask-user-queue-less-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "ask-user-queue-less-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new(
        store.clone(),
        &artifacts,
        vec![route],
        vec![hull_runtime::ProviderRegistration {
            id: provider_id.clone(),
            name: "Ask User queue-less fake provider".into(),
            adapter: Arc::new(AskUserProvider(calls.clone())),
        }],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Queue-less ask_user continuation".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Queue-less worker".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();

    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Ask the user before continuing.".into(),
        }],
    );
    let input_bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![message.clone()],
    })
    .unwrap();
    let mut input = artifact(project, "cli/queue-less-input.json", &input_bytes);
    input.media_type = Some("application/json".into());
    persist_artifact(&artifacts, &input, &input_bytes);
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "Ask before continuing".into(),
            queue_item: None,
            owner: seat,
            input,
        })
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/ask-user-queue-less.toml").unwrap(),
        ContentHash::sha256(b"queue-less ask_user route"),
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: route_id.clone(),
            route_source: route_source.clone(),
            messages: vec![message],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();

    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            8,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = &inbox.decisions[0];
    assert_eq!(decision.source_run, Some(run));
    assert!(decision.blocker_pin.is_none());
    let decision_id = decision.request.id;
    let option_id = decision.request.response_options[0].id;
    let answer = parse_args(&[
        "inbox".into(),
        "answer".into(),
        decision_id.to_string(),
        option_id.to_string(),
        "Continue".into(),
        "--json".into(),
    ])
    .unwrap();
    let answered = cli::execute(&runtime, project, &artifacts, &answer.command)
        .await
        .unwrap();
    assert_eq!(answered["answered"], true);
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].task, task);
    assert_eq!(wakes[0].target, seat);

    let wake = wakes.into_iter().next().unwrap();
    let now = Timestamp::now();
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "queue-less-ask-user-answer-proof".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2)),
            route: Some(route_id),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake: dispatched, .. } if dispatched == wake.id
    ));
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 8)
            .await
            .unwrap()
            .len(),
        0
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let transcript = cli::execute(
        &runtime,
        project,
        &artifacts,
        &CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains("Continued after the user answered.")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
