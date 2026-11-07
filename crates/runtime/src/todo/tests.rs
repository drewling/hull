use super::*;
use crate::{ProviderRegistration, Runtime, RuntimeCommand, SeatTurnLimit};
use futures_util::stream;
use hull_core::{
    AttemptId, ContentBlock, EffectId, Generation, Message, MessageId, OwnerFence, ProjectId,
    ProjectRelativePath, Role, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
    TodoStatus, ToolCallId,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
    ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use std::{
    collections::BTreeSet,
    io,
    sync::atomic::{AtomicUsize, Ordering},
};
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone)]
struct TraceBuffer(Arc<Mutex<Vec<u8>>>);

impl io::Write for TraceBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("trace buffer mutex is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for TraceBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn poisoned_todo_store_lock_is_logged_without_exposing_diagnostics_to_tool_output() {
    let store = Arc::new(Mutex::new(None));
    let store_for_poison = store.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = store_for_poison.lock().unwrap();
            panic!("test poison");
        })
        .join()
        .is_err()
    );

    let registration = tool_registration(
        store,
        Arc::new(crate::store_workers::StoreWorkerPool::new(
            crate::STORE_CONCURRENCY,
        )),
    )
    .unwrap();
    let crate::tools::ToolBackend::Host(tool) = registration.backend else {
        panic!("todo registration must use the Runtime tool backend");
    };
    let project = ProjectId::new();
    let seat = SeatId::new();
    let context = crate::tools::ToolExecutionContext {
        run: RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).unwrap(),
            OwnerFence::new(seat, Generation::new(1).unwrap()),
            Vec::new(),
        ),
        attempt: AttemptId::new(),
        effect: EffectId::new(),
    };
    let call = ToolCall::new(ToolCallId::new(), TOOL_NAME, json!({"action": "read"})).unwrap();
    let trace_bytes = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_writer(TraceBuffer(trace_bytes.clone()))
        .finish();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

    let outcome = tracing::subscriber::with_default(subscriber, || {
        executor.block_on(tool.invoke(context, call, CancellationToken::new()))
    })
    .unwrap();

    assert!(matches!(
        outcome,
        ToolOutcome::Error { ref code, ref message }
            if code == "runtime_unavailable"
                && message == "The todo store is no longer available."
    ));
    let diagnostics = String::from_utf8(trace_bytes.lock().unwrap().clone()).unwrap();
    assert!(diagnostics.contains("todo tool store mutex is poisoned"));
    assert!(diagnostics.contains("error=poisoned lock"));
    assert!(!diagnostics.contains("test poison"));
}

#[tokio::test]
async fn todo_replace_explains_uuid_format_for_plain_string_item_ids() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(Some(
        Store::open(root.path().join("store.sqlite")).unwrap(),
    )));
    let registration = tool_registration(
        store,
        Arc::new(crate::store_workers::StoreWorkerPool::new(
            crate::STORE_CONCURRENCY,
        )),
    )
    .unwrap();
    let crate::tools::ToolBackend::Host(tool) = registration.backend else {
        panic!("todo registration must use the Runtime tool backend");
    };
    let id_description =
        tool.schema().schema["properties"]["items"]["items"]["properties"]["id"]["description"]
            .as_str()
            .expect("todo item ID has a schema description");
    assert!(id_description.contains("UUID string"));
    assert!(id_description.contains("Preserve item IDs"));

    let project = ProjectId::new();
    let seat = SeatId::new();
    let context = crate::tools::ToolExecutionContext {
        run: RunContext::new(
            RunId::new(),
            TaskId::new(),
            Scope::new(project, None, None).unwrap(),
            OwnerFence::new(seat, Generation::new(1).unwrap()),
            Vec::new(),
        ),
        attempt: AttemptId::new(),
        effect: EffectId::new(),
    };
    let call = ToolCall::new(
        ToolCallId::new(),
        TOOL_NAME,
        json!({
            "action": "replace",
            "expected_revision": 0,
            "items": [{"id":"1","title":"First step","status":"in_progress"}]
        }),
    )
    .unwrap();

    let outcome = tool
        .invoke(context, call, CancellationToken::new())
        .await
        .unwrap();

    assert!(matches!(
        outcome,
        ToolOutcome::Error { ref code, ref message }
            if code == "invalid_todo_item_id"
                && message.contains("UUID strings")
                && message.contains("todo read")
    ));
}

#[test]
fn oversized_saved_plan_has_a_specific_provider_error() {
    match store_error(&StoreError::TodoPlanTooLarge) {
        ToolOutcome::Error { code, message } => {
            assert_eq!(code, "todo_plan_too_large");
            assert!(message.contains(&MAX_TODO_PLAN_SERIALIZED_BYTES.to_string()));
        }
        _ => panic!("oversized saved plans must return a visible tool error"),
    }
}

#[test]
fn invalid_active_todo_count_explains_the_rule_to_the_model() {
    for found in [0, 2] {
        let error = StoreError::caused(
            StoreError::InvalidTodoPlan,
            hull_core::TodoPlanError::InvalidActiveItemCount { found },
        );

        match store_error(&error) {
            ToolOutcome::Error { code, message } => {
                assert_eq!(code, "invalid_todo_plan");
                assert_eq!(
                    message,
                    format!(
                        "an unfinished todo plan must have exactly one item in_progress, found {found}"
                    )
                );
            }
            _ => panic!("invalid todo plans must return a useful tool error"),
        }
    }
}

#[tokio::test]
async fn todo_store_calls_share_bounded_workers_and_drain_after_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(Some(
        Store::open(root.path().join("store.sqlite")).unwrap(),
    )));
    let workers = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let first_workers = workers.clone();
    let first_store = store.clone();
    let first = tokio::spawn(async move {
        run_todo_store_call(
            first_workers,
            first_store,
            CancellationToken::new(),
            move |_store| {
                started_tx
                    .send(())
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                release_rx
                    .recv()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                Ok(())
            },
        )
        .await
    });
    tokio::task::spawn_blocking(move || started_rx.recv())
        .await
        .unwrap()
        .unwrap();

    let second_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let second_started_in_worker = second_started.clone();
    let cancellation = CancellationToken::new();
    let second = tokio::spawn(run_todo_store_call(
        workers.clone(),
        store,
        cancellation.clone(),
        move |_store| {
            second_started_in_worker.store(true, Ordering::Release);
            Ok(())
        },
    ));
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while workers.in_flight() != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    cancellation.cancel();
    assert!(matches!(second.await.unwrap(), TodoStoreCall::Cancelled));
    assert!(!second_started.load(Ordering::Acquire));
    assert_eq!(workers.in_flight(), 1);

    let drain_workers = workers.clone();
    let drain = tokio::spawn(async move { drain_workers.wait_for_idle().await });
    tokio::task::yield_now().await;
    assert!(
        !drain.is_finished(),
        "drain must wait for the active Store worker"
    );
    release_tx.send(()).unwrap();
    assert!(matches!(
        first.await.unwrap(),
        TodoStoreCall::Completed(Ok(()))
    ));
    drain.await.unwrap();
    assert_eq!(workers.in_flight(), 0);
}

type ObservedRequests = Arc<Mutex<Vec<Vec<(Role, Vec<String>)>>>>;

struct TodoToolProvider {
    calls: AtomicUsize,
    observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
    observed_messages: ObservedRequests,
    items: Vec<TodoItem>,
    finish_after_nudge: bool,
    block_second_call: Option<Arc<tokio::sync::Notify>>,
}

fn todo_replace_response(
    call_id: &str,
    expected_revision: u64,
    items: &[TodoItem],
) -> ProviderStream {
    let provider_call_id = hull_core::ProviderCallId::new(call_id).unwrap();
    let arguments = json!({
        "action": "replace",
        "expected_revision": expected_revision,
        "items": items
    });
    let events = vec![
        Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: provider_call_id.clone(),
            name: TOOL_NAME.to_owned(),
        }),
        Ok(ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: serde_json::to_string(&arguments).unwrap(),
        }),
        Ok(ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id,
            name: TOOL_NAME.to_owned(),
            arguments,
        }),
        Ok(ProviderEvent::Completed),
    ];
    Box::pin(stream::iter(events)) as ProviderStream
}

impl Provider for TodoToolProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        let messages = request
            .messages()
            .iter()
            .map(|message| {
                let text = message
                    .content()
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                (message.role(), text)
            })
            .collect();
        self.observed_messages.lock().unwrap().push(messages);
        if call_number == 0 {
            assert!(request.tools().iter().any(|tool| tool.name == TOOL_NAME));
            let items = self.items.clone();
            Box::pin(async move { Ok(todo_replace_response("todo-call", 0, &items)) })
        } else if call_number == 1 && self.finish_after_nudge {
            let items = self
                .items
                .iter()
                .cloned()
                .map(|mut item| {
                    item.status = TodoStatus::Completed;
                    item.blocked_reason = None;
                    item
                })
                .collect::<Vec<_>>();
            Box::pin(async move { Ok(todo_replace_response("todo-finish-call", 1, &items)) })
        } else {
            let observed_outcomes = self.observed_outcomes.clone();
            if let Some(started) = self.block_second_call.clone() {
                return Box::pin(async move {
                    started.notify_one();
                    cancellation.cancelled().await;
                    Err(ProviderError::Cancelled)
                });
            }
            Box::pin(async move {
                let outcomes = request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                        _ => None,
                    })
                    .collect();
                *observed_outcomes.lock().unwrap() = outcomes;
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("todo saved".to_owned())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }
}

async fn create_todo_work(runtime: &Runtime, project: ProjectId, seat: SeatId, task: TaskId) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Todo test".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Todo seat".into(),
            role: "builder".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Exercise todo tool".into(),
            queue_item: hull_core::QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
}

fn todo_runtime(root: &std::path::Path, provider: Arc<TodoToolProvider>) -> (Runtime, RouteId) {
    let route_id = RouteId::from("todo-test-route");
    let provider_id = ProviderId::from("todo-test-provider");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
        },
    );
    let runtime = Runtime::new(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Todo test provider".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    (runtime, route_id)
}

fn todo_provider(
    items: Vec<TodoItem>,
    observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
    observed_messages: ObservedRequests,
    block_second_call: Option<Arc<tokio::sync::Notify>>,
) -> Arc<TodoToolProvider> {
    Arc::new(TodoToolProvider {
        calls: AtomicUsize::new(0),
        observed_outcomes,
        observed_messages,
        items,
        finish_after_nudge: false,
        block_second_call,
    })
}

async fn generate_todo_run(
    runtime: &Runtime,
    route: RouteId,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> Result<(), RuntimeError> {
    generate_todo_run_with_message(
        runtime,
        route,
        project,
        seat,
        task,
        run,
        "Save this todo item",
    )
    .await
}

async fn generate_todo_run_with_message(
    runtime: &Runtime,
    route: RouteId,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    user_message: &str,
) -> Result<(), RuntimeError> {
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route,
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"todo route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: user_message.to_owned(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .map(|_| ())
}

async fn assert_host_read_is_project_scoped(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    expected: &hull_core::TodoPlan,
) {
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_eq!(
        runtime
            .seat_todo_plan_for_user(&context, project, seat)
            .await
            .unwrap(),
        *expected
    );
    let unrelated = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    assert!(matches!(
        runtime
            .seat_todo_plan_for_user(&unrelated, project, seat)
            .await,
        Err(RuntimeError::Store(StoreError::TodoNotAuthorized))
    ));
}

fn has_nudge_for_titles(messages: &[Vec<(Role, Vec<String>)>], titles: &[&str]) -> bool {
    messages.iter().any(|request| {
        request.iter().any(|(role, blocks)| {
            *role == Role::System
                && blocks.iter().any(|text| {
                    titles.iter().all(|title| text.contains(title))
                        && text.to_ascii_lowercase().contains("continue")
                })
        })
    })
}

fn assert_unfinished_plan_nudge(
    messages: &[Vec<(Role, Vec<String>)>],
    active_title: &str,
    pending_title: &str,
    expected_user_message: &str,
) {
    let is_nudge = |text: &str| {
        text.contains(active_title)
            && text.contains(pending_title)
            && text.to_ascii_lowercase().contains("continue")
            && text.to_ascii_lowercase().contains("blocker")
    };
    let nudge_requests = messages
        .iter()
        .filter(|request| {
            request.iter().any(|(role, blocks)| {
                *role == Role::System && blocks.iter().any(|text| is_nudge(text))
            })
        })
        .count();
    assert_eq!(
        nudge_requests, 1,
        "unfinished saved work needs one harness nudge"
    );

    let request = messages
        .iter()
        .find(|request| {
            request.iter().any(|(role, blocks)| {
                *role == Role::System && blocks.iter().any(|text| is_nudge(text))
            })
        })
        .expect("the unfinished plan nudge is present");
    let user_messages = request
        .iter()
        .filter(|(role, _)| *role == Role::User)
        .collect::<Vec<_>>();
    assert_eq!(user_messages.len(), 1, "nudge must not be a user message");
    assert!(
        user_messages
            .iter()
            .flat_map(|(_, blocks)| blocks)
            .any(|text| text == expected_user_message),
        "only the current user message is present"
    );
}

async fn assert_terminal_plan_does_not_nudge(status: TodoStatus) {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let title = format!("Terminal {status:?} plan");
    let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = todo_provider(
        vec![TodoItem {
            id: hull_core::TodoItemId::new(),
            title: title.clone(),
            status,
            blocked_reason: None,
        }],
        outcomes,
        messages.clone(),
        None,
    );
    let (runtime, route) = todo_runtime(root.path(), provider.clone());
    create_todo_work(&runtime, project, seat, task).await;
    generate_todo_run(&runtime, route, project, seat, task, RunId::new())
        .await
        .unwrap();
    assert!(
        !has_nudge_for_titles(&messages.lock().unwrap(), &[&title]),
        "finished or cancelled plans do not receive an open-todos nudge"
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

mod nudge;
