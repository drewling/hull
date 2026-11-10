use super::*;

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
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Messaging".into(),
            root: root.to_path_buf(),
        })
        .await
        .unwrap();
    let alpha = SeatId::new();
    for (seat, name) in [(alpha, "Alpha"), (SeatId::new(), "Bravo")] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: name.into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Coordinate".into(),
                outcome: "Bravo answers Alpha".into(),
                done_condition: "Alpha has the answer".into(),
                first_obligation: QueueItemId::new(),
                owner: alpha,
                source_revision: None,
            },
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
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            alpha,
            MessageId::new(),
            "start",
            Some(64),
        ))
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
                project: Some(project),
                seat: bravo,
                task: Some(task),
                from_seat: alpha,
                text: "ping".into(),
                created_at: Timestamp::now(),
            },
            Some(&hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "ping".into(),
                outcome: "ping".into(),
                done_condition: "Replied".into(),
                first_obligation: QueueItemId::new(),
                owner: bravo,
                source_revision: None,
            }),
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
