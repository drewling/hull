use super::*;
use crate::runtime_error::RuntimeStoreFailure;
use crate::{ProviderRegistration, Runtime};
use futures_util::stream;
use hull_core::{ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, TodoStatus};
use hull_providers::{
    Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest,
    ProviderStream, Route, RouteId,
};
use hull_store::Store;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn test_runtime() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("runtime.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    (root, runtime)
}

#[test]
fn plan_watch_only_rereads_its_own_plan_and_recovers_after_lag() {
    let (_root, runtime) = test_runtime();
    let project = ProjectId::new();
    let first = SeatId::new();
    let second = SeatId::new();
    let host = SeatId::new();
    let mut first_watch = PlanWatch::new(&runtime, Some(project), first);
    let mut host_watch = PlanWatch::new(&runtime, None, host);

    assert!(
        first_watch.take_stale(),
        "a new run reads its own plan once"
    );
    assert!(
        host_watch.take_stale(),
        "a new host run reads its own plan once"
    );
    assert!(!first_watch.take_stale());
    assert!(!host_watch.take_stale());

    runtime
        .inner
        .changes
        .send(crate::RuntimeChange::Todo {
            project: Some(project),
            seat: second,
        })
        .unwrap();
    assert!(
        !first_watch.take_stale(),
        "a teammate edit does not reread this seat's plan"
    );
    assert!(
        !host_watch.take_stale(),
        "a project edit does not reread Hull chat's plan"
    );

    runtime
        .inner
        .changes
        .send(crate::RuntimeChange::Todo {
            project: Some(project),
            seat: first,
        })
        .unwrap();
    assert!(
        first_watch.take_stale(),
        "an external edit to this plan rereads it"
    );

    for _ in 0..=crate::PROVISIONAL_CAPACITY {
        runtime
            .inner
            .changes
            .send(crate::RuntimeChange::Data {
                project: Some(project),
                decision: None,
            })
            .unwrap();
    }
    assert!(
        first_watch.take_stale(),
        "a lost notification rereads safely"
    );
}

#[tokio::test]
async fn cancelled_tool_waiter_owns_its_started_store_worker_until_it_finishes() {
    let (_root, runtime) = test_runtime();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (finished_tx, finished_rx) = std::sync::mpsc::channel();
    let cancellation = CancellationToken::new();
    let call_runtime = runtime.clone();
    let call_cancellation = cancellation.clone();
    let operation = tokio::spawn(async move {
        call_runtime
            .cancellable_store_call(&call_cancellation, move |_store| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                finished_tx.send(()).unwrap();
                Ok(())
            })
            .await
    });
    tokio::task::spawn_blocking(move || started_rx.recv())
        .await
        .unwrap()
        .unwrap();
    cancellation.cancel();
    tokio::task::yield_now().await;
    assert!(
        !operation.is_finished(),
        "the turn must retain its started Store call"
    );
    let drain_workers = runtime.inner.store_workers.clone();
    let drain = tokio::spawn(async move { drain_workers.wait().await });
    tokio::task::yield_now().await;
    assert!(
        !drain.is_finished(),
        "drain must wait for the started Store worker"
    );
    release_tx.send(()).unwrap();
    assert!(matches!(operation.await.unwrap(), Ok(None)));
    drain.await.unwrap();
    assert!(finished_rx.try_recv().is_ok());
}

#[tokio::test]
async fn already_cancelled_tool_call_never_dispatches() {
    let (_root, runtime) = test_runtime();
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let invoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let marker = invoked.clone();
    let result = runtime
        .cancellable_store_call(&cancellation, move |_| {
            marker.store(true, Ordering::Release);
            Ok(())
        })
        .await;
    assert!(matches!(result, Ok(None)));
    assert!(!invoked.load(Ordering::Acquire));
}

type ObservedRequests = Arc<Mutex<Vec<Vec<(Role, Vec<String>)>>>>;

// Bespoke: derives its tool calls from the todo list and blocks one call until the run is cancelled.
struct TodoToolProvider {
    calls: AtomicUsize,
    observed_outcomes: Arc<std::sync::Mutex<Vec<ToolOutcome>>>,
    observed_messages: ObservedRequests,
    items: Vec<TodoItem>,
    finish_after_nudge: bool,
    block_second_call: Option<Arc<tokio::sync::Notify>>,
}

fn todo_replace_response(call_id: &str, items: &[TodoItem]) -> ProviderStream {
    let provider_call_id = hull_core::ProviderCallId::new(call_id).unwrap();
    let items = items
        .iter()
        .map(|item| {
            let mut item = serde_json::to_value(item).unwrap();
            item.as_object_mut().unwrap().remove("id");
            item
        })
        .collect::<Vec<_>>();
    let arguments = json!({
        "action": "replace",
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
            wire_name: TOOL_NAME.to_owned(),
            arguments,
        }),
        Ok(ProviderEvent::Completed),
    ];
    Box::pin(stream::iter(events)) as ProviderStream
}

impl Provider for TodoToolProvider {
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
            Box::pin(async move { Ok(todo_replace_response("todo-call", &items)) })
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
            Box::pin(async move { Ok(todo_replace_response("todo-finish-call", &items)) })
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
        .create_project(project, "Todo test".into(), std::env::temp_dir())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Todo seat".into(), "builder".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Exercise todo tool".into(), seat)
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
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route,
                max_output_tokens: Some(32),
            },
            vec![Message::from_text(Role::User, user_message.to_owned())],
            None,
        )
        .await
}

async fn assert_host_read_is_project_scoped(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    expected: &hull_core::TodoPlan,
) {
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(page.project, expected.project);
    assert_eq!(page.seat, expected.seat);
    assert_eq!(page.revision, expected.revision);
    assert_eq!(page.offset, 0);
    assert_eq!(page.items, expected.items);
    assert_eq!(usize::try_from(page.total_items), Ok(expected.items.len()));
    assert!(page.next_cursor.is_none());
    let unrelated = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    assert!(matches!(
        runtime
            .seat_todo_plan_page_for_user(&unrelated, Some(project), seat, None)
            .await,
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Todo(
            hull_store::TodoErrorKind::NotAuthorized
        ))))
    ));
}

fn has_nudge_for_titles(messages: &[Vec<(Role, Vec<String>)>], titles: &[&str]) -> bool {
    messages.iter().any(|request| {
        request.iter().any(|(role, blocks)| {
            *role == Role::System
                && blocks.iter().any(|text| {
                    titles.iter().all(|title| text.contains(title))
                        && text.to_ascii_lowercase().contains("current request")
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
            && text.to_ascii_lowercase().contains("current request")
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

mod nudge;
