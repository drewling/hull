use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, EventCursor, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, TokenUsage, ToolCall, ToolOutcome, ToolSchema,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, RuntimeError, RuntimeTool, ShutdownMode,
    ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration,
};
use hull_store::{Store, StoreError};
use std::{
    env,
    fs::{self, OpenOptions},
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

const CHILD_MODE: &str = "HULL_F5C_INTERRUPTED_MODE";
const DATABASE: &str = "HULL_F5C_INTERRUPTED_DATABASE";
const PROJECT: &str = "HULL_F5C_INTERRUPTED_PROJECT";
const TASK: &str = "HULL_F5C_INTERRUPTED_TASK";
const OWNER: &str = "HULL_F5C_INTERRUPTED_OWNER";
const RUN: &str = "HULL_F5C_INTERRUPTED_RUN";
const FIRST_ATTEMPT: &str = "HULL_F5C_INTERRUPTED_FIRST_ATTEMPT";
const FIRST_COMMAND: &str = "HULL_F5C_INTERRUPTED_FIRST_COMMAND";
const MESSAGE: &str = "HULL_F5C_INTERRUPTED_MESSAGE";
const EFFECT_LOG: &str = "effect-invocations.log";
const ROUTE_ID: &str = "f5c-interrupted-route";
const TOOL_NAME: &str = "qa.count_effect";
const PROVIDER_CALL_ID: &str = "f5c-count-effect";
const EFFECT_RESULT_COMMITTED: &str = "F5C_EFFECT_RESULT_COMMITTED_BEFORE_RUN_TERMINAL";
const RETRY_COMPLETED: &str = "F5C_INTERRUPTED_RETRY_COMPLETED_ONCE";

#[derive(Clone, Copy)]
enum ProviderMode {
    StopAfterSettledEffect,
    CompleteRetry,
}

struct InterruptedProvider {
    mode: ProviderMode,
    calls: AtomicUsize,
}

impl Provider for InterruptedProvider {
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
        let call_index = self.calls.fetch_add(1, Ordering::SeqCst);
        let mode = self.mode;
        Box::pin(async move {
            match (mode, call_index) {
                (ProviderMode::StopAfterSettledEffect, 0) => {
                    assert!(request.tools().iter().any(|tool| tool.name == TOOL_NAME));
                    let provider_call_id = ProviderCallId::new(PROVIDER_CALL_ID).unwrap();
                    let arguments = serde_json::json!({"value": "write once"});
                    let fragment = serde_json::to_string(&arguments).unwrap();
                    Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::ToolCallStarted {
                            index: 0,
                            provider_call_id: provider_call_id.clone(),
                            name: TOOL_NAME.to_owned(),
                        }),
                        Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                        Ok(ProviderEvent::ToolCallComplete {
                            index: 0,
                            provider_call_id,
                            name: TOOL_NAME.to_owned(),
                            arguments,
                        }),
                        Ok(ProviderEvent::Usage(TokenUsage {
                            input: 7,
                            output: 2,
                            cache_read: Some(0),
                            cache_write: Some(0),
                            cache_write_details: None,
                        })),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream)
                }
                (ProviderMode::StopAfterSettledEffect, 1) => {
                    assert!(
                        request
                            .messages()
                            .iter()
                            .flat_map(Message::content)
                            .any(|block| matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Success { .. }))),
                        "the next provider request must follow durable successful tool settlement"
                    );
                    println!("{EFFECT_RESULT_COMMITTED}");
                    io::stdout()
                        .flush()
                        .expect("flush crash synchronization marker");
                    Ok(Box::pin(stream::pending()) as ProviderStream)
                }
                (ProviderMode::CompleteRetry, 0) => Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("retry completed".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 9,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream),
                (_, other) => panic!("unexpected provider request {other}"),
            }
        })
    }
}

struct CountedEffectTool {
    schema: ToolSchema,
    log_path: PathBuf,
}

impl RuntimeTool for CountedEffectTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        let log_path = self.log_path.clone();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Ok(ToolOutcome::Cancelled);
            }
            let value = call.arguments()["value"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path)
                .map_err(|_| ToolFailure)?;
            writeln!(log, "{value}").map_err(|_| ToolFailure)?;
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "external effect recorded".to_owned(),
                }],
            })
        })
    }
}

fn route() -> Route {
    let provider = ProviderId::from("f5c-interrupted-provider");
    Route::new(
        RouteId::from(ROUTE_ID),
        provider,
        "https://example.invalid",
        "f5c-qa-model",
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

fn runtime_for_child(root: &Path, mode: ProviderMode) -> Runtime {
    fs::create_dir_all(root.join("project")).expect("create project root");
    let schema_json = serde_json::json!({
        "type": "object",
        "properties": {"value": {"type": "string"}},
        "required": ["value"],
        "additionalProperties": false
    });
    let schema = ToolSchema {
        name: TOOL_NAME.to_owned(),
        version: 1,
        schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_json).unwrap()),
        schema: schema_json,
    };
    let provider_id = ProviderId::from("f5c-interrupted-provider");
    Runtime::new_with_tools(
        Store::open(root.join("store.sqlite")).expect("open SQLite Store"),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: provider_id,
            name: "F5c interrupted acceptance provider".to_owned(),
            adapter: Arc::new(InterruptedProvider {
                mode,
                calls: AtomicUsize::new(0),
            }),
        }],
        vec![ToolRegistration::new(Arc::new(CountedEffectTool {
            schema,
            log_path: root.join(EFFECT_LOG),
        }))],
    )
    .expect("build Runtime")
}

#[derive(Clone, Copy)]
struct Identity {
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
    run: RunId,
    first_attempt: AttemptId,
    first_command: CommandId,
    message: MessageId,
}

impl Identity {
    fn from_environment() -> Self {
        let read = |key| env::var(key).expect("identity environment variable");
        Self {
            project: serde_json::from_str(&read(PROJECT)).unwrap(),
            task: serde_json::from_str(&read(TASK)).unwrap(),
            owner: serde_json::from_str(&read(OWNER)).unwrap(),
            run: serde_json::from_str(&read(RUN)).unwrap(),
            first_attempt: serde_json::from_str(&read(FIRST_ATTEMPT)).unwrap(),
            first_command: serde_json::from_str(&read(FIRST_COMMAND)).unwrap(),
            message: serde_json::from_str(&read(MESSAGE)).unwrap(),
        }
    }
}

fn generate_command(ids: Identity, command_id: CommandId, attempt: AttemptId) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id,
        run: ids.run,
        attempt,
        task: ids.task,
        scope: Scope::new(ids.project, None, None).unwrap(),
        owner: ids.owner,
        route: RouteId::from(ROUTE_ID),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/f5c-interrupted.toml").unwrap(),
            ContentHash::sha256(b"F5c interrupted test route"),
        ),
        messages: vec![Message::new(
            ids.message,
            Role::User,
            vec![ContentBlock::Text {
                text: "record the effect once, then finish after explicit retry".to_owned(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    }
}

fn retry_interrupted_command(
    ids: Identity,
    command_id: CommandId,
    attempt: AttemptId,
) -> RuntimeCommand {
    RuntimeCommand::RetryInterrupted {
        command_id,
        project: ids.project,
        run: ids.run,
        attempt,
        messages: vec![Message::new(
            ids.message,
            Role::User,
            vec![ContentBlock::Text {
                text: "record the effect once, then finish after explicit retry".to_owned(),
            }],
        )],
        max_output_tokens: Some(64),
    }
}

fn child_command(mode: &str, root: &Path, ids: Identity) -> Command {
    let mut command = Command::new(env::current_exe().expect("integration test executable"));
    command
        .arg("--exact")
        .arg("f5c_interrupted_child_process_entrypoint")
        .arg("--nocapture")
        .env(CHILD_MODE, mode)
        .env(DATABASE, root.join("store.sqlite"))
        .env(PROJECT, serde_json::to_string(&ids.project).unwrap())
        .env(TASK, serde_json::to_string(&ids.task).unwrap())
        .env(OWNER, serde_json::to_string(&ids.owner).unwrap())
        .env(RUN, serde_json::to_string(&ids.run).unwrap())
        .env(
            FIRST_ATTEMPT,
            serde_json::to_string(&ids.first_attempt).unwrap(),
        )
        .env(
            FIRST_COMMAND,
            serde_json::to_string(&ids.first_command).unwrap(),
        )
        .env(MESSAGE, serde_json::to_string(&ids.message).unwrap());
    command
}

async fn run_first_child(root: &Path, ids: Identity) {
    let runtime = runtime_for_child(root, ProviderMode::StopAfterSettledEffect);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: ids.project,
            name: "F5c interrupted Runtime acceptance".to_owned(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: ids.project,
            seat: ids.owner,
            name: "Recovery owner".to_owned(),
            role: "implementer".to_owned(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: ids.project,
            task: ids.task,
            title: "interrupted and explicitly retried".to_owned(),
            queue_item: QueueItemId::new(),
            owner: ids.owner,
        })
        .await
        .unwrap();
    let command = generate_command(ids, ids.first_command, ids.first_attempt);
    let _generation = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.submit(command).await }
    });
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

async fn pipe_prompt_reconciles_after_kill(runtime: &Runtime, root: &Path, project: ProjectId) {
    let artifact_root = root.join("artifacts");
    let pipe_error = hull_runtime::cli::run_pipe_prompt(
        runtime,
        project,
        root,
        &artifact_root,
        "continue after restart",
    )
    .await
    .expect_err("the test intentionally has no provider route configured");
    assert!(
        pipe_error
            .to_string()
            .contains("No provider route is configured")
    );
}

async fn recover_and_retry(root: &Path, ids: Identity) {
    let runtime = runtime_for_child(root, ProviderMode::CompleteRetry);
    pipe_prompt_reconciles_after_kill(&runtime, root, ids.project).await;
    let recovered = runtime.startup_snapshot(ids.project, 256).await.unwrap();
    assert!(recovered.runs.iter().any(|record| {
        record.context.run == ids.run && record.state == hull_core::RunState::Interrupted
    }));
    assert!(recovered.attempts.iter().any(|record| {
        record.run == ids.run
            && record.attempt == ids.first_attempt
            && record.state == hull_core::AttemptState::Interrupted
    }));

    let implicit_retry = runtime
        .submit(generate_command(ids, CommandId::new(), AttemptId::new()))
        .await;
    assert!(
        matches!(
            implicit_retry,
            Err(RuntimeError::Store(StoreError::InvalidTransition))
        ),
        "ordinary Generate must not silently resume an interrupted run"
    );

    let retry_attempt = AttemptId::new();
    runtime
        .submit(retry_interrupted_command(
            ids,
            CommandId::new(),
            retry_attempt,
        ))
        .await
        .expect("explicit retry resumes the interrupted run");

    let completed = runtime.startup_snapshot(ids.project, 256).await.unwrap();
    assert!(completed.runs.iter().any(|record| {
        record.context.run == ids.run && record.state == hull_core::RunState::Completed
    }));
    assert!(completed.attempts.iter().any(|record| {
        record.run == ids.run
            && record.attempt == ids.first_attempt
            && record.state == hull_core::AttemptState::Interrupted
    }));
    assert!(completed.attempts.iter().any(|record| {
        record.run == ids.run
            && record.attempt == retry_attempt
            && record.state == hull_core::AttemptState::Completed
    }));
    assert_eq!(
        fs::read_to_string(root.join(EFFECT_LOG))
            .unwrap()
            .lines()
            .count(),
        1
    );

    let events = runtime
        .events_after(ids.project, EventCursor::ZERO)
        .await
        .unwrap();
    let intents = events
        .events
        .iter()
        .filter_map(|record| match &record.event {
            hull_core::DomainEvent::EffectIntent {
                run,
                attempt,
                effect,
                ..
            } if *run == ids.run && *attempt == ids.first_attempt => Some(*effect),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(intents.len(), 1, "one durable effect intent was admitted");
    let settlements = events
        .events
        .iter()
        .filter(|record| {
            matches!(
                &record.event,
                hull_core::DomainEvent::EffectSettled {
                    effect,
                    outcome: ToolOutcome::Success { .. },
                } if intents.contains(effect)
            )
        })
        .count();
    assert_eq!(
        settlements, 1,
        "the effect settled once before process death"
    );
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers before child exit");
    println!("{RETRY_COMPLETED}");
    io::stdout().flush().unwrap();
}

#[tokio::test]
async fn f5c_interrupted_child_process_entrypoint() {
    let Ok(mode) = env::var(CHILD_MODE) else {
        return;
    };
    let ids = Identity::from_environment();
    let database = PathBuf::from(env::var_os(DATABASE).expect("database environment"));
    let root = database.parent().unwrap();
    match mode.as_str() {
        "run-first-turn" => run_first_child(root, ids).await,
        "recover-and-retry" => Box::pin(recover_and_retry(root, ids)).await,
        _ => panic!("unknown child mode {mode}"),
    }
}

#[test]
fn pipe_startup_recovers_a_killed_owner_without_repeating_settled_effect() {
    let root = TempDir::new().expect("isolated SQLite/project root");
    let ids = Identity {
        project: ProjectId::new(),
        task: TaskId::new(),
        owner: SeatId::new(),
        run: RunId::new(),
        first_attempt: AttemptId::new(),
        first_command: CommandId::new(),
        message: MessageId::new(),
    };
    let mut process =
        kill_harness::KillHarness::spawn(&mut child_command("run-first-turn", root.path(), ids))
            .expect("start first Runtime process");
    process
        .wait_for_output(EFFECT_RESULT_COMMITTED, Duration::from_secs(20))
        .expect("observe committed tool result while the generation remains active");
    assert_eq!(
        fs::read_to_string(root.path().join(EFFECT_LOG))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let status = process
        .kill9_and_wait()
        .expect("kill and reap active Runtime process");
    assert!(
        !status.success(),
        "first Runtime must be killed before terminal settlement"
    );
    // kill9_and_wait has reaped the owner process; startup should recover the still-unexpired lease.
    let output = child_command("recover-and-retry", root.path(), ids)
        .output()
        .expect("open the same SQLite project in a new Runtime process");
    assert!(
        output.status.success(),
        "recovery and explicit retry must succeed; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RETRY_COMPLETED));
    assert_eq!(
        fs::read_to_string(root.path().join(EFFECT_LOG))
            .unwrap()
            .lines()
            .count(),
        1,
        "recovery and retry must not repeat the already settled external effect"
    );
}
