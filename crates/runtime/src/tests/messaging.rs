use super::*;

#[tokio::test]
async fn send_message_reports_definite_rejection_before_persistence() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let context = crate::ToolExecutionContext {
        run: hull_core::RunContext {
            run: RunId::new(),
            owner: SeatId::HULL_LEAD,
            target: hull_core::RunTarget::Host,
        },
        attempt: hull_core::AttemptId::from_number(1).unwrap(),
    };
    let call = hull_core::ToolCall::new(
        hull_core::ToolCallId::new(),
        "send_message",
        serde_json::json!({"to":"Garden lead", "text":"Plant tomatoes"}),
    )
    .unwrap();
    let outcome = crate::tools::messaging::send_message(&runtime, context.clone(), &call).await;
    assert!(
        matches!(outcome, ToolOutcome::Error { ref code, ref message }
        if code == "send_failed" && message == "The message was not saved.")
    );
    let invalid = hull_core::ToolCall::new(
        hull_core::ToolCallId::new(),
        "send_message",
        serde_json::json!({"to":"Garden lead", "text":" "}),
    )
    .unwrap();
    assert!(
        matches!(crate::tools::messaging::send_message(&runtime, context, &invalid).await,
        ToolOutcome::Error { ref code, .. } if code == "invalid_message")
    );
}

#[tokio::test]
async fn store_worker_distinguishes_rejection_before_dispatch_from_a_worker_failure() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let pool = Arc::new(crate::store_workers::StoreWorkerPool::new(1));
    let invoked = Arc::new(AtomicBool::new(false));
    let marker = invoked.clone();
    let closed = Arc::new(Mutex::new(None));
    let result = pool
        .call(closed, move |_| {
            marker.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(result, Err(RuntimeError::ShuttingDown)));
    assert!(!invoked.load(Ordering::SeqCst));

    let poisoned = Arc::new(Mutex::new(None));
    let lock = poisoned.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = lock.lock().unwrap();
            panic!("poison the test-only Store handle");
        })
        .join()
        .is_err()
    );
    let marker = invoked.clone();
    let result = pool
        .call(poisoned, move |_| {
            marker.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::StoreWorkerAdmissionFailed)
    ));
    assert!(!invoked.load(Ordering::SeqCst));

    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let marker = invoked.clone();
    let result: Result<(), RuntimeError> = pool
        .call(Arc::new(Mutex::new(Some(store))), move |_| {
            marker.store(true, Ordering::SeqCst);
            panic!("simulate worker failure after dispatch");
        })
        .await;
    assert!(matches!(result, Err(RuntimeError::StoreWorkerFailed)));
    assert!(invoked.load(Ordering::SeqCst));
}

/// Bespoke: two seats interleave their turns, so it answers by request content, not call order.
/// Alpha messages Bravo, Bravo replies, and Alpha's next turn sees the reply.
struct MessagingProvider {
    user_texts: Mutex<Vec<String>>,
    reply_seen: tokio::sync::mpsc::UnboundedSender<()>,
}

fn tool_call(name: &str, arguments: serde_json::Value) -> ProviderStream {
    let provider_call_id = ProviderCallId::new("message-call").unwrap();
    let name = name.to_owned();
    Box::pin(stream::iter(vec![
        Ok(ProviderEvent::ToolCallStarted {
            index: 0,
            provider_call_id: provider_call_id.clone(),
            name: name.clone(),
        }),
        Ok(ProviderEvent::ToolCallComplete {
            index: 0,
            provider_call_id,
            name,
            arguments,
        }),
        Ok(ProviderEvent::Completed),
    ]))
}

impl Provider for MessagingProvider {
    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let last = request.messages().last().cloned().unwrap();
        let text = last.content().iter().find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        });
        // The runtime places a pending turn's user message after its tool-call exchange.
        let answered_tool = request.messages().len() >= 2
            && request.messages()[request.messages().len() - 2].role() == Role::Tool;
        let stream = match text.as_deref() {
            _ if answered_tool => text_stream("sent"),
            Some("start") => tool_call(
                "send_message",
                serde_json::json!({"to": "Bravo", "text": "ping"}),
            ),
            Some(text) if text.ends_with("ping") => tool_call(
                "send_message",
                serde_json::json!({"to": "alpha", "text": "pong"}),
            ),
            Some(text) if text.ends_with("pong") => {
                self.reply_seen.send(()).unwrap();
                text_stream("got it")
            }
            _ => return Box::pin(async { Err(ProviderError::Transient) }),
        };
        if let (false, Some(text)) = (answered_tool, text) {
            self.user_texts.lock().unwrap().push(text);
        }
        Box::pin(async move { Ok(stream) })
    }
}

fn text_stream(text: &str) -> ProviderStream {
    Box::pin(stream::iter(vec![
        Ok(ProviderEvent::TextDelta(text.into())),
        Ok(ProviderEvent::Completed),
    ]))
}

fn messaging_runtime(
    root: &std::path::Path,
    provider: Arc<MessagingProvider>,
    project: ProjectId,
) -> Runtime {
    let runtime = test_runtime_with_tools(
        root,
        provider,
        vec![ToolRegistration::project_send_message(project)],
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            )),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

/// A project with seats Alpha and Bravo and one task owned by Alpha.
async fn two_seat_project(
    root: &std::path::Path,
    provider: Arc<MessagingProvider>,
) -> (Runtime, ProjectId, SeatId, TaskId) {
    let project = ProjectId::new();
    let runtime = messaging_runtime(root, provider, project);
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Messaging".into(),
            root.to_path_buf(),
        )
        .await
        .unwrap();
    let alpha = SeatId::new();
    for (seat, name) in [(alpha, "Alpha"), (SeatId::new(), "Bravo")] {
        runtime
            .create_seat(
                CommandId::new(),
                project,
                seat,
                name.into(),
                "worker".into(),
            )
            .await
            .unwrap();
    }
    let task = TaskId::new();
    runtime
        .create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Coordinate".into(),
            outcome: "Bravo answers Alpha".into(),
            done_condition: "Alpha has the answer".into(),
            owner: alpha,
            source_revision: None,
        })
        .await
        .unwrap();

    (runtime, project, alpha, task)
}

#[tokio::test]
async fn seat_message_wakes_idle_seat_and_its_reply_reaches_the_sender() {
    let root = tempfile::tempdir().unwrap();
    let (reply_seen, mut replies) = tokio::sync::mpsc::unbounded_channel();
    let provider = Arc::new(MessagingProvider {
        user_texts: Mutex::new(Vec::new()),
        reply_seen,
    });
    let (runtime, project, alpha, task) = two_seat_project(root.path(), provider.clone()).await;
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        alpha,
        MessageId::new(),
        "start",
        Some(64),
    )
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), replies.recv())
        .await
        .expect("Alpha should receive Bravo's reply")
        .unwrap();

    let texts = provider.user_texts.lock().unwrap().clone();
    assert!(
        texts[1].contains("Message from Alpha (a teammate on this project)"),
        "{texts:?}"
    );
    assert!(
        texts[2].contains("Message from Bravo (a teammate on this project)"),
        "{texts:?}"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify the durable message handoff and provider turn through the public Runtime lifecycle."
)]
async fn admitted_pending_message_is_consumed_before_provider_turn() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("handled")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), Vec::new());
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Pending".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Recipient".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let store = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let message = hull_store::PendingMessage {
        id: MessageId::new(),
        seat,
        work: Some((project, task)),
        from_seat: SeatId::HULL_LEAD,
        text: "handle once".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    store
        .insert_pending_message(
            &message,
            Some(&hull_core::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::of_project(project),
                title: "handle once".into(),
                outcome: "handle once".into(),
                done_condition: "Done".into(),
                owner: seat,
                source_revision: None,
            }),
            None,
        )
        .unwrap();
    let mut admitted = runtime.subscribe_run_admitted();
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), admitted.recv())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    let transcript = store.transcripts_for_run(event.run).unwrap();
    assert_eq!(
        transcript
            .iter()
            .filter(|record| record.message.role() == Role::User)
            .count(),
        1
    );
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 1);
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
}

#[tokio::test]
async fn saved_message_is_delivered_after_restart_without_opening_the_project() {
    let root = tempfile::tempdir().unwrap();
    let (reply_seen, mut replies) = tokio::sync::mpsc::unbounded_channel();
    let first_provider = Arc::new(MessagingProvider {
        user_texts: Mutex::new(Vec::new()),
        reply_seen: reply_seen.clone(),
    });
    let (runtime, project, alpha, _) = two_seat_project(root.path(), first_provider).await;
    let bravo = runtime
        .seat_view_snapshot(project, 10)
        .await
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.display_name == "Bravo")
        .unwrap()
        .seat;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let task = TaskId::new();
    let id = MessageId::new();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .insert_pending_message(
            &hull_store::PendingMessage {
                id,
                seat: bravo,
                work: Some((project, task)),
                from_seat: alpha,
                text: "ping".into(),
                display_text: None,
                created_at: Timestamp::now(),
            },
            Some(&hull_core::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "ping".into(),
                outcome: "ping".into(),
                done_condition: "Replied".into(),
                owner: bravo,
                source_revision: None,
            }),
            None,
        )
        .unwrap();
    drop(store);

    let provider = Arc::new(MessagingProvider {
        user_texts: Mutex::new(Vec::new()),
        reply_seen,
    });
    let runtime = messaging_runtime(root.path(), provider, project);
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), replies.recv())
        .await
        .expect("the saved message should be delivered and answered")
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
}
