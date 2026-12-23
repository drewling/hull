use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hull_core::{
    ContentBlock, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolCall, ToolOutcome,
    ToolSchema,
};
use hull_providers::RouteId;
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, Runtime, RuntimeTool, SeatMessageExecution,
    ShutdownMode, ToolExecutionContext, ToolFuture, ToolRegistration, host_tool_registrations,
    testing::{ScriptedProvider, tool_turn},
};
use tokio_util::sync::CancellationToken;

struct SignalTool {
    project: ProjectId,
    schema: ToolSchema,
    entered: Arc<tokio::sync::Notify>,
    takes: Duration,
    finished: Arc<AtomicUsize>,
}

impl SignalTool {
    fn new(project: ProjectId, name: &str, takes: Duration) -> Self {
        let folder = std::path::Path::new("/");
        let mut schema = host_tool_registrations(project, folder)
            .into_iter()
            .find(|tool| tool.schema().name == "project.list_seats")
            .unwrap()
            .schema()
            .clone();
        schema.name = name.into();
        Self {
            project,
            schema,
            entered: Arc::default(),
            takes,
            finished: Arc::default(),
        }
    }
}

impl RuntimeTool for SignalTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn project_scope(&self) -> Option<ProjectId> {
        Some(self.project)
    }
    fn invoke(&self, _: ToolExecutionContext, _: ToolCall, _: CancellationToken) -> ToolFuture<'_> {
        Box::pin(async move {
            // Timed from before the signal, so a test may advance the clock as soon as it hears it.
            #[expect(
                clippy::disallowed_methods,
                reason = "The tool's duration, which tests skip on a paused clock."
            )]
            let work = tokio::time::sleep(self.takes);
            self.entered.notify_one();
            work.await;
            self.finished.fetch_add(1, Ordering::SeqCst);
            Ok(ToolOutcome::Success { content: vec![] })
        })
    }
}

#[tokio::test]
async fn cancelling_code_mode_interrupts_javascript_and_drains_worker() {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let route = RouteId::from("code-cancel");
    let tool = SignalTool::new(project, "signal", Duration::ZERO);
    let entered = tool.entered.clone();
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "code",
        "code_mode",
        serde_json::json!({
            "code":"await tools.signal({}); while (true) {}"
        }),
    )]));
    let (routes, providers) =
        crate::scripted_registry(route.clone(), "code-cancel-provider", "scripted", provider);
    let runtime = Runtime::open_with_tools(
        scratch.path(),
        routes,
        providers,
        vec![ToolRegistration::new(Arc::new(tool))],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), scratch.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Seat".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    let generating = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .generate(
                    seat,
                    SeatMessageExecution {
                        run,
                        work: Some((Scope::of_project(project), task)),
                        route,
                        max_output_tokens: None,
                    },
                    vec![Message::from_text(Role::User, "Run code")],
                    None,
                )
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), runtime.cancel(run))
        .await
        .unwrap()
        .unwrap();
    drop(generating.await.unwrap());
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
}

/// Runs `code` in code mode with a `signal` tool and returns the tool result the model saw.
async fn code_mode_result(code: &str) -> String {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task, run) = (SeatId::new(), TaskId::new(), RunId::new());
    let route = RouteId::from("code-result");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("code", "code_mode", serde_json::json!({"code": code})),
        hull_runtime::testing::text_turn("done"),
    ]));
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "code-result-provider",
        "scripted",
        provider.clone(),
    );
    let runtime = Runtime::open_with_tools(
        scratch.path(),
        routes,
        providers,
        vec![ToolRegistration::new(Arc::new(SignalTool::new(
            project,
            "signal",
            Duration::ZERO,
        )))],
        None,
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), scratch.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Seat".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route,
                max_output_tokens: None,
            },
            vec![Message::from_text(Role::User, "Run code")],
            None,
        )
        .await
        .unwrap();
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
                _ => None,
            })
            .collect()
    })
}

#[tokio::test]
async fn a_script_error_keeps_the_calls_that_finished_and_omits_an_empty_list() {
    let failed = code_mode_result("await tools.signal({}); throw new Error('boom');").await;
    assert!(
        failed.contains("boom") && failed.contains("signal: success"),
        "{failed}"
    );
    let early = code_mode_result("throw new Error('early');").await;
    assert!(
        early.contains("early") && !early.contains("Tool calls"),
        "{early}"
    );
    let ok = code_mode_result("return 1;").await;
    assert!(!ok.contains("Tool calls"), "{ok}");
}

/// Moves the clock past `by` without waiting for it.
pub(crate) async fn skip(by: Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// Runs `turn` beside two steered messages. `save` returns at once, `slow` takes 200 seconds and
/// `stall` 400. Skips each of `waits` once the named tool is running, then returns the request
/// that follows the tool turn and how often each tool finished.
async fn seat_with_waiting_messages(
    turn: hull_runtime::testing::Turn,
    waits: &[(&str, u64)],
) -> (Vec<Message>, [usize; 3]) {
    let scratch = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let (seat, task) = (SeatId::new(), TaskId::new());
    let route = RouteId::from("stall");
    let tools = [("save", 0), ("slow", 200), ("stall", 400)]
        .map(|(name, seconds)| SignalTool::new(project, name, Duration::from_secs(seconds)));
    let finished = tools.each_ref().map(|tool| tool.finished.clone());
    let entered = tools
        .each_ref()
        .map(|tool| (tool.schema.name.clone(), tool.entered.clone()));
    let provider = Arc::new(ScriptedProvider::new(vec![
        turn,
        hull_runtime::testing::text_turn("done"),
    ]));
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "stall-provider",
        "scripted",
        provider.clone(),
    );
    let runtime = Runtime::open_with_tools(
        scratch.path(),
        routes,
        providers,
        tools
            .into_iter()
            .map(|tool| ToolRegistration::new(Arc::new(tool)))
            .collect(),
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone()],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Project".into(), scratch.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Seat".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Task".into(), seat)
        .await
        .unwrap();
    let send = async |text: &str| {
        let run = RunId::new();
        let input = DeliverSeatMessageInput {
            steer_busy: false,
            seat,
            message: Message::from_text(Role::User, text),
            execution: SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: route.clone(),
                max_output_tokens: None,
            },
        };
        let handle = runtime
            .send_to_seat_with_cancellation(input, CancellationToken::new())
            .await
            .unwrap();
        (run, handle)
    };
    let (_, first) = send("Build the montage").await;
    let mut waiting = Vec::new();
    for (index, (name, seconds)) in waits.iter().enumerate() {
        let (_, entered) = entered.iter().find(|(tool, _)| tool == name).unwrap();
        tokio::time::timeout(Duration::from_secs(30), entered.notified())
            .await
            .expect("the tool starts");
        if index == 0 {
            for text in ["update one", "update two"] {
                let (run, handle) = send(text).await;
                assert!(runtime.steer_queued_seat_message(run).await.unwrap());
                waiting.push(handle);
            }
        }
        skip(Duration::from_secs(*seconds)).await;
    }
    tokio::time::timeout(Duration::from_secs(30), first.wait_for_completion())
        .await
        .expect("the seat recovers without being stopped")
        .unwrap();
    // Long enough for a tool Hull stopped waiting for to return.
    skip(Duration::from_secs(100)).await;
    tokio::time::timeout(
        Duration::from_secs(30),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .expect("no stalled tool is left running")
    .unwrap();
    assert_eq!(provider.request_count(), 2, "nothing is sent or run again");
    let messages = provider.requests(|requests| requests[1].messages.clone());
    (messages, finished.map(|count| count.load(Ordering::SeqCst)))
}

fn assert_updates_arrive_once_in_order(messages: &[Message]) {
    let text = format!("{messages:?}");
    assert_eq!(text.matches("update one").count(), 1, "{text}");
    assert_eq!(text.matches("update two").count(), 1, "{text}");
    assert!(text.find("update one") < text.find("update two"), "{text}");
}

#[tokio::test]
async fn a_tool_that_never_returns_releases_the_seat_to_its_waiting_messages() {
    let direct = tool_turn("stall", "stall", serde_json::json!({}));
    let (messages, finished) = seat_with_waiting_messages(direct, &[("stall", 331)]).await;
    let text = format!("{messages:?}");
    assert!(
        text.contains("tool_timed_out") && text.contains("may still have acted"),
        "{text}"
    );
    assert_updates_arrive_once_in_order(&messages);
    assert_eq!(finished, [0, 0, 0], "a late result is dropped");

    // The script catches the failure and tries to go on, which must not repeat any work.
    let script = tool_turn(
        "code",
        "code_mode",
        serde_json::json!({"code": "await tools.save({}); for (let i = 0; i < 3; i++) { try { await tools.stall({}); } catch {} } await tools.save({}); return 'all saved';"}),
    );
    let (messages, finished) = seat_with_waiting_messages(script, &[("stall", 331)]).await;
    let text = format!("{messages:?}");
    assert!(text.contains("save: success\\nstall: unknown\""), "{text}");
    assert_updates_arrive_once_in_order(&messages);
    assert_eq!(finished, [1, 0, 0], "finished work stays and is not redone");
}

#[tokio::test]
async fn a_script_whose_slow_calls_keep_finishing_is_not_cut_off() {
    let script = tool_turn(
        "code",
        "code_mode",
        serde_json::json!({"code": "for (let i = 0; i < 3; i++) await tools.slow({}); return 'montage ready';"}),
    );
    let (messages, finished) = seat_with_waiting_messages(script, &[("slow", 200); 3]).await;
    let text = format!("{messages:?}");
    // The script's own source is in the transcript too, so look for the result form.
    assert!(text.contains("Text { text: \"montage ready"), "{text}");
    assert_updates_arrive_once_in_order(&messages);
    assert_eq!(finished, [0, 3, 0]);
}
