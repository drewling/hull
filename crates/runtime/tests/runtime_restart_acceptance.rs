#![allow(dead_code, unused_imports)]
use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage, ToolOutcome,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ToolRegistration};
use hull_store::Store;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[path = "support/kill_harness.rs"]
mod kill_harness;

const CHILD_MODE: &str = "HULL_F5B_RESTART_MODE";
const DATABASE: &str = "HULL_F5B_RESTART_DATABASE";
const PROJECT: &str = "HULL_F5B_RESTART_PROJECT";
const TASK: &str = "HULL_F5B_RESTART_TASK";
const OWNER: &str = "HULL_F5B_RESTART_OWNER";
const RUN: &str = "HULL_F5B_RESTART_RUN";
const ATTEMPT: &str = "HULL_F5B_RESTART_ATTEMPT";
const COMMAND: &str = "HULL_F5B_RESTART_COMMAND";
const MESSAGE: &str = "HULL_F5B_RESTART_MESSAGE";
const ROUTE: &str = "f5b-restart-route";
const TOOL_CALL_ID: &str = "f5b-restart-write";
const MARKER: &str = "F5B_EFFECT_SETTLED_AND_RESULT_COMMITTED";
const FILE_PATH: &str = "checkpoint.txt";
const FILE_CONTENT: &str = "effect settled once before process kill";

struct RestartProvider {
    calls: AtomicUsize,
}

impl Provider for RestartProvider {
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
        Box::pin(async move {
            if turn == 0 {
                assert!(
                    request
                        .tools()
                        .iter()
                        .any(|tool| tool.name == "project.write_file")
                );
                let provider_call_id = ProviderCallId::new(TOOL_CALL_ID).unwrap();
                let arguments = serde_json::json!({
                    "path": FILE_PATH,
                    "content": FILE_CONTENT,
                    "expected_hash": null
                });
                let fragment = serde_json::to_string(&arguments).unwrap();
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.write_file".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.write_file".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 5,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                let calls = request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolCall(call) => Some(call),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let results = request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => Some(result),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let observed_success = calls.iter().any(|call| {
                    call.provider_call_id()
                        .is_some_and(|id| id.as_str() == TOOL_CALL_ID)
                        && results.iter().any(|result| {
                            result.call_id() == call.id()
                                && matches!(result.outcome(), ToolOutcome::Success { .. })
                        })
                });
                assert!(
                    observed_success,
                    "second provider request must include settled tool result"
                );
                println!("{MARKER}");
                io::stdout().flush().expect("flush durable-result marker");
                Ok(Box::pin(stream::pending()) as ProviderStream)
            }
        })
    }
}

fn route() -> Route {
    let provider = ProviderId::from("f5b-restart-provider");
    Route::new(
        RouteId::from(ROUTE),
        provider,
        "https://example.invalid",
        "qa-restart-model",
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
    )
}

fn child_with_identity(mode: &str, root: &Path, ids: &RestartIdentity) -> Command {
    let mut command = Command::new(env::current_exe().expect("integration test executable"));
    command
        .arg("--exact")
        .arg("f5b_runtime_child_restart_entrypoint")
        .arg("--nocapture")
        .env(CHILD_MODE, mode)
        .env(DATABASE, root.join("store.sqlite"))
        .env(PROJECT, serde_json::to_string(&ids.project).unwrap())
        .env(TASK, serde_json::to_string(&ids.task).unwrap())
        .env(OWNER, serde_json::to_string(&ids.owner).unwrap())
        .env(RUN, serde_json::to_string(&ids.run).unwrap())
        .env(ATTEMPT, serde_json::to_string(&ids.attempt).unwrap())
        .env(COMMAND, serde_json::to_string(&ids.command).unwrap())
        .env(MESSAGE, serde_json::to_string(&ids.message).unwrap());
    command
}

struct RestartIdentity {
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    run: RunId,
    attempt: AttemptId,
    command: CommandId,
    message: MessageId,
}

impl RestartIdentity {
    fn from_environment() -> Self {
        Self {
            project: serde_json::from_str(&env::var(PROJECT).expect("project ID env")).unwrap(),
            task: serde_json::from_str(&env::var(TASK).expect("task ID env")).unwrap(),
            owner: serde_json::from_str(&env::var(OWNER).expect("owner ID env")).unwrap(),
            run: serde_json::from_str(&env::var(RUN).expect("run ID env")).unwrap(),
            attempt: serde_json::from_str(&env::var(ATTEMPT).expect("attempt ID env")).unwrap(),
            command: serde_json::from_str(&env::var(COMMAND).expect("command ID env")).unwrap(),
            message: serde_json::from_str(&env::var(MESSAGE).expect("message ID env")).unwrap(),
        }
    }
}

fn generate_command(ids: &RestartIdentity) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id: ids.command,
        run: ids.run,
        attempt: ids.attempt,
        task: ids.task,
        scope: Scope::new(ids.project, None, None).unwrap(),
        owner: ids.owner,
        route: RouteId::from(ROUTE),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/f5b-restart.toml").unwrap(),
            ContentHash::sha256(b"f5b restart route"),
        ),
        messages: vec![Message::new(
            ids.message,
            Role::User,
            vec![ContentBlock::Text {
                text: "write one durable checkpoint".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    }
}

fn runtime_for_child(root: &Path, ids: &RestartIdentity, with_provider: bool) -> Runtime {
    fs::create_dir_all(root.join("project")).unwrap();
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let routes = if with_provider {
        vec![route()]
    } else {
        Vec::new()
    };
    let providers = if with_provider {
        vec![ProviderRegistration {
            id: ProviderId::from("f5b-restart-provider"),
            name: "F5b restart acceptance provider".into(),
            adapter: Arc::new(RestartProvider {
                calls: AtomicUsize::new(0),
            }),
        }]
    } else {
        Vec::new()
    };
    let tools = if with_provider {
        vec![ToolRegistration::project_file_write(
            ids.project,
            root.join("project"),
        )]
    } else {
        Vec::new()
    };
    Runtime::new_with_tools(store, root.join("artifacts"), routes, providers, tools).unwrap()
}

async fn create_restart_work(runtime: &Runtime, ids: &RestartIdentity) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: ids.project,
            name: "F5b process restart acceptance".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: ids.project,
            seat: ids.owner,
            name: "Worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: ids.project,
            task: ids.task,
            title: "settled effect before process kill".into(),
            queue_item: QueueItemId::new(),
            owner: ids.owner,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn f5b_runtime_child_restart_entrypoint() {
    let Ok(mode) = env::var(CHILD_MODE) else {
        return;
    };
    let ids = RestartIdentity::from_environment();
    let database = PathBuf::from(env::var_os(DATABASE).expect("database env"));
    let root = database.parent().expect("database parent");
    let runtime = runtime_for_child(root, &ids, mode == "run-and-wait");

    match mode.as_str() {
        "run-and-wait" => {
            create_restart_work(&runtime, &ids).await;
            let _generation = tokio::spawn({
                let runtime = runtime.clone();
                async move { runtime.submit(generate_command(&ids)).await }
            });
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }
        "replay-after-reopen" => {
            let receipt = runtime
                .submit(generate_command(&ids))
                .await
                .expect("same-command replay must return its durable admission receipt");
            assert!(receipt.last_cursor.is_some());
            let events = runtime
                .events_after(ids.project, EventCursor::ZERO)
                .await
                .expect("recovered event page");
            let intent_effects = events
                .events
                .iter()
                .filter_map(|event| match &event.event {
                    hull_core::DomainEvent::EffectIntent { run, effect, .. } if *run == ids.run => {
                        Some(*effect)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            let settled_successes = events
                .events
                .iter()
                .filter(|event| {
                    matches!(
                        &event.event,
                        hull_core::DomainEvent::EffectSettled {
                            effect,
                            outcome: ToolOutcome::Success { .. },
                        } if intent_effects.contains(effect)
                    )
                })
                .count();
            assert_eq!(
                intent_effects.len(),
                1,
                "replay must not append another effect intent"
            );
            assert_eq!(
                settled_successes, 1,
                "the original settled effect remains durable"
            );
            let checkpoint = root.join("project").join(FILE_PATH);
            assert_eq!(
                fs::read_to_string(checkpoint).unwrap(),
                "external edit after the settled effect"
            );
            runtime
                .shutdown(hull_runtime::ShutdownMode::Drain)
                .await
                .unwrap();
            println!("F5B_REOPEN_REPLAY_NO_EFFECT_REPLAY");
            io::stdout().flush().unwrap();
        }
        _ => panic!("unknown child mode: {mode}"),
    }
}

#[test]
fn settled_runtime_effect_survives_child_kill_and_is_not_replayed_after_reopen() {
    let root = TempDir::new().expect("isolated shared project root");
    let ids = RestartIdentity {
        project: ProjectId::new(),
        task: TaskId::new(),
        owner: SeatId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        command: CommandId::new(),
        message: MessageId::new(),
    };
    let mut child = child_with_identity("run-and-wait", root.path(), &ids);
    let mut process =
        kill_harness::KillHarness::spawn(&mut child).expect("start production Runtime child");
    process
        .wait_for_output(MARKER, Duration::from_secs(15))
        .expect("observe second provider request after effect/result commits");
    let checkpoint = root.path().join("project").join(FILE_PATH);
    assert_eq!(fs::read_to_string(&checkpoint).unwrap(), FILE_CONTENT);

    let killed = process
        .kill9_and_wait()
        .expect("SIGKILL and reap Runtime child");
    assert!(
        !killed.success(),
        "the first Runtime process must be killed"
    );
    fs::write(&checkpoint, "external edit after the settled effect").unwrap();

    let output = child_with_identity("replay-after-reopen", root.path(), &ids)
        .output()
        .expect("start a new Runtime process against the same SQLite project");
    assert!(
        output.status.success(),
        "reopened Runtime must replay the original receipt without dispatch; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("F5B_REOPEN_REPLAY_NO_EFFECT_REPLAY"));
    assert_eq!(
        fs::read_to_string(checkpoint).unwrap(),
        "external edit after the settled effect",
        "settled file effect must not be reinstalled by command replay"
    );
}
