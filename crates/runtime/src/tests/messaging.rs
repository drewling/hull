use super::*;
use crate::tools::messaging::{SendMessageFailure, SendSeatMessageInput, Settle};

fn assignment_text_blocks<'a>(
    request: &'a hull_providers::testing::RecordedRequest,
    assignment: &str,
) -> Vec<&'a str> {
    request
        .messages
        .iter()
        .find(|message| {
            message.content().iter().any(
                |block| matches!(block, ContentBlock::Text { text } if text.contains(assignment)),
            )
        })
        .expect("the request includes its delegated assignment")
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn send_message_reports_failure_without_resending() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let context = crate::ToolExecutionContext {
        runtime: runtime.clone(),
        run: hull_core::RunContext {
            run: RunId::new(),
            owner: runtime.hull_seat_id(),
            target: hull_core::RunTarget::Host,
        },
        attempt: hull_core::AttemptId::from_number(1).unwrap(),
        assistant_message: hull_core::MessageId::new(),
        project_root: None,
        tool_round: 0,
        effect: Default::default(),
        code_mode: None,
        code_mode_scope: None,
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
        if code == "send_failed" && message == "Message sending did not complete. Do not automatically resend.")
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
async fn send_message_identifies_invalid_project_and_seat_ids_before_delivery() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    let context = crate::ToolExecutionContext {
        runtime: runtime.clone(),
        run: hull_core::RunContext {
            run: RunId::new(),
            owner: runtime.hull_seat_id(),
            target: hull_core::RunTarget::Host,
        },
        attempt: hull_core::AttemptId::from_number(1).unwrap(),
        assistant_message: hull_core::MessageId::new(),
        project_root: None,
        tool_round: 0,
        effect: Default::default(),
        code_mode: None,
        code_mode_scope: None,
    };
    for arguments in [
        serde_json::json!({"project_id": ProjectId::new(), "text":"Investigate"}),
        serde_json::json!({"project_id": ProjectId::new(), "to":"Worker", "text":"Investigate"}),
    ] {
        let call =
            hull_core::ToolCall::new(hull_core::ToolCallId::new(), "send_message", arguments)
                .unwrap();

        assert!(matches!(
            crate::tools::messaging::send_message(&runtime, context.clone(), &call).await,
            ToolOutcome::Error { ref code, ref message }
                if code == "unknown_project"
                    && message == "`project_id` does not name a project. For a seat in your own project, omit it and use `to`. Otherwise copy the exact ID from list_projects."
        ));
    }
    let project = ProjectId::new();
    let other = ProjectId::new();
    let foreign = SeatId::new();
    let folder = tempfile::tempdir().unwrap();
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_project(other, "Private".into(), folder.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(other, foreign, "Private".into(), "worker".into())
        .await
        .unwrap();
    let run = context.run.clone();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run.run,
                target: run.target,
                seat: run.owner,
                route_id: "scripted-route".into(),
                model: "scripted".into(),
            })
        })
        .await
        .unwrap();
    for seat in [SeatId::new(), foreign] {
        let call = hull_core::ToolCall::new(
            hull_core::ToolCallId::new(),
            "send_message",
            serde_json::json!({"project_id": project, "seat_id": seat, "text":"Investigate"}),
        )
        .unwrap();
        assert!(matches!(
            crate::tools::messaging::send_message(&runtime, context.clone(), &call).await,
            ToolOutcome::Error { ref code, ref message }
                if code == "unknown_recipient" && message.contains("seat_id")
                    && message.contains("project.list_seats") && !message.contains("Private")
        ));
    }
    runtime
        .store_call(move |store| {
            for id in [project, other] {
                assert!(store.project_active_work(id)?.items.is_empty());
                assert!(store.pending_messages(Some(id))?.is_empty());
            }
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn no_reply_receipt_keeps_the_resolved_recipient_project() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let recipient = SeatId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        vec![ToolRegistration::project_send_message(project)],
    );
    runtime
        .create_project(project, "Garden".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, recipient, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let run = hull_core::RunContext {
        run: RunId::new(),
        owner: runtime.hull_seat_id(),
        target: hull_core::RunTarget::Host,
    };
    runtime
        .store_call({
            let run = run.clone();
            move |store| {
                store.begin_run(&hull_store::NewRun {
                    id: run.run,
                    target: run.target,
                    seat: run.owner,
                    route_id: "scripted-route".into(),
                    model: "scripted".into(),
                })
            }
        })
        .await
        .unwrap();
    let context = crate::ToolExecutionContext {
        runtime: runtime.clone(),
        run,
        attempt: hull_core::AttemptId::from_number(1).unwrap(),
        assistant_message: hull_core::MessageId::new(),
        project_root: None,
        tool_round: 0,
        effect: Default::default(),
        code_mode: None,
        code_mode_scope: None,
    };
    let call = hull_core::ToolCall::new(
        hull_core::ToolCallId::new(),
        "send_message",
        serde_json::json!({
            "project_id": project,
            "seat_id": recipient,
            "text": "A one-way update",
            "no_reply": true,
        }),
    )
    .unwrap();

    let ToolOutcome::Success { content } =
        crate::tools::messaging::send_message(&runtime, context, &call).await
    else {
        panic!("one-way message should be accepted");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected a receipt");
    };
    let receipt: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(receipt["project"], project.to_string());
    assert!(receipt["task"].is_null());
    runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
}

#[tokio::test]
async fn successful_wait_for_reply_ends_the_delegator_turn_without_another_model_call() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let sender = SeatId::new();
    let worker = SeatId::new();
    let sender_task = TaskId::new();
    let worker_task = TaskId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "delegate",
        "send_message",
        serde_json::json!({
            "project_id": project,
            "seat_id": worker,
            "text": "Investigate this",
            "wait_for_reply": true,
        }),
    )]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_send_message(project)],
    );
    runtime
        .create_project(project, "Wait".into(), root.path().into())
        .await
        .unwrap();
    for (seat, task, name) in [
        (sender, sender_task, "Sender"),
        (worker, worker_task, "Worker"),
    ] {
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_task(project, task, "Work".into(), seat)
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: RunId::new(),
                target: hull_core::RunTarget::Project {
                    project,
                    task: worker_task,
                },
                seat: worker,
                route_id: "scripted-route".into(),
                model: "scripted".into(),
            })
        })
        .await
        .unwrap();
    let run = RunId::new();
    runtime
        .generate(
            sender,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), sender_task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: None,
            },
            vec![Message::from_text(Role::User, "delegate")],
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    let page = runtime
        .transcript_page(Some(project), run, None, 100, 65536)
        .await
        .unwrap();
    assert!(
        page.blocks.iter().all(|block| block
            .message
            .content()
            .iter()
            .all(|part| !matches!(part, ContentBlock::Text { text } if text.is_empty()))),
        "an empty answer breaks the next provider request"
    );
    assert_eq!(provider.request_count(), 1);
}

#[tokio::test]
async fn a_new_seats_brief_leads_its_first_delegated_provider_request_only() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("first reply"),
        text_turn("second reply"),
        text_turn("sender reply"),
        text_turn("sender reply"),
    ]));
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), Vec::new());
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = ProjectId::new();
    let sender = SeatId::new();
    let recipient = SeatId::new();
    runtime
        .create_project(project, "Briefs".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, sender, "Sender".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .store_change(Some(project), None, move |store| {
            store.create_seat_configured(hull_core::CreateSeatInput {
                project,
                seat: recipient,
                name: "Recipient".into(),
                role: "worker".into(),
                icon: None,
                role_prompt: None,
                actor: Actor::User,
                initial_model: None,
                checkout: None,
                first_brief: Some("BRIEF_TOKEN".into()),
            })
        })
        .await
        .unwrap();
    let recipient_key = recipient.to_string();
    let for_recipient = |request: &&hull_providers::testing::RecordedRequest| {
        request.cache_key.as_deref() == Some(recipient_key.as_str())
    };
    for assignment in ["first assignment", "second assignment"] {
        runtime
            .queue_seat_message(
                (Some(project), recipient),
                sender,
                (assignment.into(), None),
                None,
                None,
                crate::tools::messaging::Settle::No,
            )
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if provider.requests(|requests| {
                    requests.iter().filter(for_recipient).any(|request| {
                        request.messages.iter().flat_map(Message::content).any(|block| {
                            matches!(block, ContentBlock::Text { text } if text.contains(assignment))
                        })
                    })
                }) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    provider.requests(|requests| {
        let delegated = requests.iter().filter(for_recipient).collect::<Vec<_>>();
        assert_eq!(
            delegated.len(),
            2,
            "both delegated requests reached the provider"
        );
        let first = assignment_text_blocks(delegated[0], "first assignment");
        assert!(first[0].contains("BRIEF_TOKEN"));
        assert!(first[1].contains("first assignment"));
        assert!(
            first[1].contains("do not delegate it to yourself"),
            "the recipient receives its role with its first assignment"
        );
        let second = assignment_text_blocks(delegated[1], "second assignment");
        assert!(second.iter().any(|text| text.contains("second assignment")));
        assert!(
            second
                .iter()
                .any(|text| text.contains("do not delegate it to yourself"))
        );
        assert!(!second.iter().any(|text| text.contains("BRIEF_TOKEN")));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn store_worker_distinguishes_rejection_before_dispatch_from_a_worker_failure() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let tracker = tokio_util::task::TaskTracker::new();
    let invoked = Arc::new(AtomicBool::new(false));
    let marker = invoked.clone();
    let closed = Arc::new(Mutex::new(None));
    let result = crate::store_workers::call(&tracker, closed, move |_| {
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
    let result = crate::store_workers::call(&tracker, poisoned, move |_| {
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
    let result: Result<(), RuntimeError> =
        crate::store_workers::call(&tracker, Arc::new(Mutex::new(Some(store))), move |_| {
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
            wire_name: "message-call".into(),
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
        let answered_tool = last.role() == Role::Tool;
        let stream = match text.as_deref() {
            _ if answered_tool => text_stream("sent"),
            Some("start") => tool_call(
                "send_message",
                serde_json::json!({"to": "Bravo", "text": "ping"}),
            ),
            Some(text) if text.ends_with("ping") => text_stream("pong"),
            Some(text) if text.contains("pong") => {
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
        .create_project(project, "Messaging".into(), root.to_path_buf())
        .await
        .unwrap();
    let alpha = SeatId::new();
    for (seat, name) in [(alpha, "Alpha"), (SeatId::new(), "Bravo")] {
        runtime
            .create_seat(project, seat, name.into(), "worker".into())
            .await
            .unwrap();
    }
    let task = TaskId::new();
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Coordinate".into(),
            outcome: "Bravo answers Alpha".into(),
            done_condition: Some("Alpha has the answer".into()),
            owner: alpha,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Do the requested work.",
            )],
        })
        .await
        .unwrap();

    (runtime, project, alpha, task)
}

/// The labelled input a project send saves with its task.
fn saved_input(id: MessageId, (sender, label, text): (&str, &str, &str)) -> Message {
    Message::new(
        id,
        Role::User,
        vec![ContentBlock::Text {
            text: format!("Message from {sender}:\n\n{text}"),
        }],
    )
    .with_sender_label(label.into())
}

#[tokio::test]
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
        .create_project(project, "Pending".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Recipient".into(), "worker".into())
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
    let slow_root = root.path().join("slow-project");
    std::fs::create_dir(&slow_root).unwrap();
    let slow_project = ProjectId::new();
    let slow_seat = SeatId::new();
    runtime
        .create_project(slow_project, "Slow".into(), slow_root)
        .await
        .unwrap();
    runtime
        .create_seat(
            slow_project,
            slow_seat,
            "Slow recipient".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    store
        .insert_pending_message(
            &hull_store::PendingMessage {
                id: MessageId::new(),
                seat: slow_seat,
                work: None,
                from_seat: runtime.hull_seat_id(),
                text: "wait for the project context".into(),
                display_text: None,
                created_at: Timestamp::now(),
                user_message: None,
            },
            None,
        )
        .unwrap();
    let slow_gate = runtime
        .project_context_registration_gate(slow_project)
        .await;
    let slow_registration = slow_gate.acquire().await.unwrap();
    let message = hull_store::PendingMessage {
        id: MessageId::new(),
        seat,
        work: Some((project, task)),
        from_seat: runtime.hull_seat_id(),
        text: "handle once".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let input = saved_input(
        message.id,
        (
            "Hull (send_message to \"Hull\" to reach it)",
            "Hull",
            "handle once",
        ),
    );
    store
        .insert_pending_message(
            &message,
            Some((
                &hull_core::CreateWorkInput {
                    task,
                    scope: Scope::of_project(project),
                    title: "handle once".into(),
                    outcome: "handle once".into(),
                    done_condition: Some("Done".into()),
                    owner: seat,
                    input: vec![input.clone()],
                },
                None,
            )),
        )
        .unwrap();
    let mut admitted = crate::testing::run_starts(&runtime);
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
    let shutting_down = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.shutdown(ShutdownMode::Drain).await }
    });
    eventually("shutdown closes admission", || async {
        runtime.begin_public_operation().is_err()
    })
    .await;
    assert!(
        !shutting_down.is_finished(),
        "shutdown must supervise the blocked recovery"
    );
    drop(slow_registration);
    tokio::time::timeout(std::time::Duration::from_secs(5), shutting_down)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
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
    let task = TaskId::new();
    let id = MessageId::new();
    let input = saved_input(
        id,
        (
            "Alpha (a teammate on this project)",
            "Messaging / Alpha",
            "ping",
        ),
    );
    let (_alpha_task, alpha_run) = begin_requester(&runtime, project, alpha).await;
    runtime
        .store_call(move |store| {
            store.insert_pending_message_for_run(
                &hull_store::PendingMessage {
                    id,
                    seat: bravo,
                    work: Some((project, task)),
                    from_seat: alpha,
                    text: "ping".into(),
                    display_text: None,
                    created_at: Timestamp::now(),
                    user_message: None,
                },
                Some((
                    &hull_core::CreateWorkInput {
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        title: "ping".into(),
                        outcome: "ping".into(),
                        done_condition: Some("Replied".into()),
                        owner: bravo,
                        input: vec![input.clone()],
                    },
                    None,
                )),
                (alpha_run, None),
                false,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.finish_run(alpha_run, hull_core::RunState::Completed, alpha, None)
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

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

#[tokio::test]
async fn a_new_project_lists_its_lead_in_the_first_listing() {
    let root = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Garden".into(), project_root.path().into())
        .await
        .unwrap();

    let page = runtime
        .store_call(|store| store.list_project_entries(0, 10))
        .await
        .unwrap();
    let entry = page
        .entries
        .iter()
        .find(|entry| entry.project.id == project)
        .unwrap();
    let lead = entry
        .lead_seat
        .expect("the first listing includes the lead");
    let designation = runtime.project_lead_designation(project).await.unwrap();
    assert_eq!(designation.seat, Some(lead));
    let roster = runtime.project_roster(project, 10).await.unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(roster.seats[0].id, lead);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn retrying_an_existing_project_finishes_lead_provisioning() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open_local(data.path()).await.unwrap();
    let existing = ProjectId::new();
    let root = project_root.path().to_path_buf();
    runtime
        .store_call({
            let root = root.clone();
            move |store| store.create_project(existing, "Garden", &root)
        })
        .await
        .unwrap();

    let outcome = runtime
        .create_project(ProjectId::new(), "Garden".into(), root)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        hull_core::ProjectCreationOutcome::AlreadyExists(existing)
    );
    let roster = runtime.project_roster(existing, 10).await.unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(
        runtime
            .project_lead_designation(existing)
            .await
            .unwrap()
            .seat,
        Some(roster.seats[0].id)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// One project whose seat Bravo is mid-task, for tests of what waits behind a running turn.
#[derive(Clone, Copy)]
pub(super) struct BusySeat {
    pub(super) project: ProjectId,
    pub(super) alpha: SeatId,
    pub(super) bravo: SeatId,
    pub(super) task: TaskId,
}

async fn busy_seat_runtime(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
    ids: BusySeat,
) -> Runtime {
    busy_seat_runtime_with_tools(root, provider, ids, Vec::new()).await
}

async fn busy_seat_runtime_with_tools(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
    ids: BusySeat,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let runtime = test_runtime_with_tools(root, provider, tools);
    set_up_busy_seat(&runtime, root, ids).await;
    runtime
        .create_work(hull_core::CreateWorkInput {
            task: ids.task,
            scope: Scope::of_project(ids.project),
            title: "Busy".into(),
            outcome: "Keep working".into(),
            done_condition: Some("Done".into()),
            owner: ids.bravo,
            input: vec![Message::from_text(Role::User, "Start")],
        })
        .await
        .unwrap();
    runtime
}

pub(super) async fn set_up_busy_seat(runtime: &Runtime, root: &std::path::Path, ids: BusySeat) {
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(ids.project, "Queue".into(), root.to_path_buf())
        .await
        .unwrap();
    for (seat, name) in [(ids.alpha, "Alpha"), (ids.bravo, "Bravo")] {
        runtime
            .create_seat(ids.project, seat, name.into(), "worker".into())
            .await
            .unwrap();
    }
}

async fn begin_requester(runtime: &Runtime, project: ProjectId, seat: SeatId) -> (TaskId, RunId) {
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Ask for a count".into(),
            outcome: "Find the number of beds".into(),
            done_condition: Some("The count is known".into()),
            owner: seat,
            input: vec![Message::from_text(Role::User, "Count the beds")],
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "scripted-route".into(),
                model: "scripted".into(),
            })
        })
        .await
        .unwrap();
    (task, run)
}

fn user_input(ids: BusySeat, blocks: Vec<ContentBlock>) -> crate::DeliverSeatMessageInput {
    crate::DeliverSeatMessageInput {
        steer_busy: false,
        seat: ids.bravo,
        message: Message::new(MessageId::new(), Role::User, blocks),
        execution: crate::SeatMessageExecution {
            run: RunId::new(),
            work: Some((Scope::of_project(ids.project), ids.task)),
            route: RouteId::from("scripted-route"),
            max_output_tokens: None,
        },
    }
}

async fn until_queued(runtime: &Runtime, project: Option<ProjectId>, seat: SeatId, count: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while runtime.queued_seat_messages(project, seat).unwrap().len() != count {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the messages should be waiting for the seat");
}

/// A busy seat holds a correction from the user and a request from a teammate. Only the user's
/// can be taken back, whose saved copy goes with it, and the request still arrives once.
#[tokio::test]
async fn only_the_users_queued_message_can_be_taken_back() {
    let root = tempfile::tempdir().unwrap();
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("one"), text_turn("two")]).with_gate_at_call(
            0,
            started.clone(),
            release.clone(),
        ),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    let text = |text: &str| vec![ContentBlock::Text { text: text.into() }];
    let first = runtime
        .send_to_seat(user_input(ids, text("first")))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    // Command expansion keeps an internal instruction layer in the message while exposing only
    // the original command as `display_text`. Taking it back must restore what the user typed,
    // never the hidden instruction layer.
    let mut correction = user_input(
        ids,
        vec![
            ContentBlock::Text {
                text: "Internal command instruction: apply the database playbook.".into(),
            },
            ContentBlock::Text {
                text: "/staging-database".into(),
            },
        ],
    );
    correction.message = correction
        .message
        .with_display_text("/staging-database".into());
    let correction_run = correction.execution.run;
    runtime.send_to_seat(correction).await.unwrap();
    runtime
        .queue_seat_message(
            (Some(ids.project), ids.bravo),
            ids.alpha,
            ("check the logs".into(), None),
            None,
            None,
            crate::tools::messaging::Settle::No,
        )
        .await
        .unwrap();
    until_queued(&runtime, Some(ids.project), ids.bravo, 2).await;

    let waiting = runtime
        .queued_seat_messages(Some(ids.project), ids.bravo)
        .unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|queued| queued.from_user)
            .collect::<Vec<_>>(),
        [true, false]
    );
    assert!(!waiting[0].steering && waiting[1].steering);
    assert_eq!(waiting[1].message.sender_label(), Some("Queue / Alpha"));
    let request_run = waiting[1].run;
    assert!(
        runtime
            .take_back_seat_message(request_run)
            .await
            .unwrap()
            .is_none(),
        "a teammate's request is not the user's to take back"
    );
    let saved = runtime
        .store_call(move |store| store.pending_messages(Some(ids.project)))
        .await
        .unwrap();
    assert_eq!(saved.len(), 2);
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_take_back BEFORE DELETE ON pending_messages BEGIN SELECT RAISE(ABORT, 'injected delete failure'); END;",
        )
        .unwrap();
    assert!(
        runtime
            .take_back_seat_message(correction_run)
            .await
            .is_err()
    );
    assert_eq!(
        runtime
            .queued_seat_messages(Some(ids.project), ids.bravo)
            .unwrap()
            .len(),
        2,
        "a failed durable delete leaves the message queued"
    );
    connection
        .execute_batch("DROP TRIGGER reject_take_back;")
        .unwrap();
    let taken = runtime
        .take_back_seat_message(correction_run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken, waiting[0].message);
    assert_eq!(
        runtime
            .composer_draft(ids.bravo)
            .await
            .unwrap()
            .map(|draft| draft.text),
        Some("/staging-database".into()),
        "take-back restores the command the user typed, not its private expansion"
    );
    let saved = runtime
        .store_call(move |store| store.pending_messages(Some(ids.project)))
        .await
        .unwrap();
    assert_eq!(saved.len(), 1, "only the teammate's request stays saved");
    assert_eq!(saved[0].from_seat, ids.alpha);

    let cancellation_run = RunId::new();
    let mut cancellation_input = user_input(ids, text("cancel this correction"));
    cancellation_input.execution.run = cancellation_run;
    let cancelled = runtime.send_to_seat(cancellation_input).await.unwrap();
    assert!(runtime.cancel_seat_message(cancellation_run).await.unwrap());
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), cancelled.admitted)
            .await
            .unwrap()
            .unwrap(),
        Err(RuntimeError::RunNotActive)
    ));
    let saved = runtime
        .store_call(move |store| store.pending_messages(Some(ids.project)))
        .await
        .unwrap();
    assert_eq!(
        saved.len(),
        1,
        "a cancelled user message is not replayed after restart"
    );

    release.notify_one();
    first.wait_for_completion().await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    // Alpha may have received its answer before shutdown. Count only Bravo's reads.
    let bravo = ids.bravo.to_string();
    let seen = provider.requests(|requests| {
        requests
            .iter()
            .filter(|request| request.cache_key.as_deref() == Some(bravo.as_str()))
            .map(|request| format!("{:?}", request.messages))
            .collect::<Vec<_>>()
    });
    assert_eq!(seen.len(), 2);
    assert!(seen[1].contains("check the logs"));
    assert_eq!(
        seen[1].matches("Text { text: \"Message from Alpha").count(),
        1
    );
    assert!(!seen.concat().contains("staging database"));
}

#[tokio::test]
async fn busy_delivery_preference_is_saved_when_the_message_is_queued() {
    let root = tempfile::tempdir().unwrap();
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("one"), text_turn("two")]).with_gate_at_call(
            0,
            started.clone(),
            release.clone(),
        ),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(root.path(), provider, ids).await;
    let first = runtime
        .send_to_seat(user_input(
            ids,
            vec![ContentBlock::Text {
                text: "first".into(),
            }],
        ))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();

    let queued = runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: true,
            ..user_input(
                ids,
                vec![ContentBlock::Text {
                    text: "correct the count".into(),
                }],
            )
        })
        .await
        .unwrap();
    until_queued(&runtime, Some(ids.project), ids.bravo, 1).await;
    assert!(queued.queued);
    assert!(
        runtime
            .queued_seat_messages(Some(ids.project), ids.bravo)
            .unwrap()[0]
            .steering,
        "the queued row records delivery intent before admission returns"
    );

    release.notify_waiters();
    first.wait_for_completion().await.unwrap();
    drop(queued);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn steering_delivers_each_correction_once_even_across_cancellation() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Stop {
        Never,
        BeforeClaim,
        AfterClaim,
    }
    for project_seat in [false, true] {
        for stop in [Stop::Never, Stop::BeforeClaim, Stop::AfterClaim] {
            let root = tempfile::tempdir().unwrap();
            let started = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let provider = ScriptedProvider::new(vec![
                tool_turn("read", "todo", serde_json::json!({"action":"read"})),
                text_turn("corrected"),
            ]);
            let provider = Arc::new(if stop == Stop::AfterClaim {
                provider.with_gate(started.clone(), release.clone())
            } else {
                provider.with_gate_at_call(0, started.clone(), release.clone())
            });
            let ids = BusySeat {
                project: ProjectId::new(),
                alpha: SeatId::new(),
                bravo: SeatId::new(),
                task: TaskId::new(),
            };
            let runtime = if project_seat {
                busy_seat_runtime(root.path(), provider.clone(), ids).await
            } else {
                test_runtime_with(root.path(), provider.clone())
            };
            let project = project_seat.then_some(ids.project);
            let seat = if project_seat {
                ids.bravo
            } else {
                runtime.hull_seat_id()
            };
            let input = |text: &str| {
                let mut message = user_input(ids, vec![ContentBlock::Text { text: text.into() }]);
                if !project_seat {
                    message.seat = seat;
                    message.execution.work = None;
                }
                message
            };
            let first = input("prepare the release");
            let run = first.execution.run;
            let first = runtime.send_to_seat(first).await.unwrap();
            started.notified().await;
            let correction = input("keep the changelog concise");
            let queued = correction.execution.run;
            let correction = runtime.send_to_seat(correction).await.unwrap();
            until_queued(&runtime, project, seat, 1).await;
            assert!(runtime.steer_queued_seat_message(queued).await.unwrap());

            if stop != Stop::BeforeClaim {
                release.notify_one();
                if stop == Stop::AfterClaim {
                    started.notified().await;
                }
            }
            if stop == Stop::Never {
                first.wait_for_completion().await.unwrap();
            } else {
                assert!(runtime.cancel_seat_message(run).await.unwrap());
                assert!(matches!(
                    first.wait_for_completion().await,
                    Err(RuntimeError::Provider(
                        hull_providers::ProviderError::Cancelled
                    ))
                ));
            }
            if stop == Stop::BeforeClaim {
                correction.wait_for_completion().await.unwrap();
            } else {
                assert!(matches!(
                    correction.admitted.await.unwrap(),
                    Err(RuntimeError::RunSteered)
                ));
            }
            provider.requests(|requests| {
                assert_eq!(requests.len(), 2, "{project:?} {stop:?}");
                assert_eq!(
                    requests[1]
                        .messages
                        .iter()
                        .flat_map(|m| m.content())
                        .filter_map(|b| match b {
                            ContentBlock::Text { text } => Some(text),
                            _ => None,
                        })
                        .map(|text| text.matches("keep the changelog concise").count())
                        .sum::<usize>(),
                    1,
                    "{project:?} {stop:?}"
                );
            });
            assert!(
                runtime
                    .queued_seat_messages(project, seat)
                    .unwrap()
                    .is_empty()
            );
            let pending = runtime
                .store_call(move |store| store.pending_messages(project))
                .await
                .unwrap();
            assert!(
                pending.is_empty(),
                "correction left for replay: {project:?} {stop:?}"
            );
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_reply_already_consumed_with_its_group_clears_the_hull_queue_without_another_turn() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("combined")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = test_runtime_with(root.path(), provider.clone());
    let hull = runtime.hull_seat_id();
    let input = |message| crate::DeliverSeatMessageInput {
        steer_busy: false,
        seat: hull,
        message,
        execution: crate::SeatMessageExecution {
            run: RunId::new(),
            work: None,
            route: RouteId::from("scripted-route"),
            max_output_tokens: None,
        },
    };
    let first = runtime
        .send_to_seat(input(saved_input(
            MessageId::new(),
            ("Team", "Team", "both results"),
        )))
        .await
        .unwrap();
    started.notified().await;

    let reply = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: hull,
        work: None,
        from_seat: SeatId::new(),
        text: "second result".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let queued = input(saved_input(reply.id, ("Bravo", "Bravo", &reply.text)));
    let run = queued.execution.run;
    let (id, saved) = (reply.id, reply.clone());
    runtime
        .store_call(move |store| store.insert_pending_message(&saved, None))
        .await
        .unwrap();
    let receipt = runtime
        .send_saved_message(queued, Some(reply))
        .await
        .unwrap();
    assert_eq!(runtime.queued_seat_messages(None, hull).unwrap().len(), 1);
    // Another turn has already read this reply's saved row.
    runtime
        .store_call(move |store| store.delete_pending_message(id))
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    release.notify_one();
    first.wait_for_completion().await.unwrap();
    assert!(matches!(
        receipt.admitted.await.unwrap(),
        Err(RuntimeError::RunNotActive)
    ));
    let mut refreshed = false;
    while let Ok(change) = changes.try_recv() {
        if let crate::RuntimeChange::Run(change) = change
            && change.run == run
            && change.owner == hull
            && change.project.is_none()
        {
            refreshed = true;
        }
    }
    assert!(refreshed);
    assert!(runtime.queued_seat_messages(None, hull).unwrap().is_empty());
    assert_eq!(provider.requests(|requests| requests.len()), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// The user's waiting messages and their files are saved when they queue, and a relaunch reads
/// them to the seat in the order they were sent.
#[tokio::test]
async fn queued_user_messages_and_files_are_delivered_in_order_after_a_crash_or_a_quit() {
    for quit in [false, true] {
        queued_user_messages_survive_a_relaunch(quit).await;
    }
}

async fn queued_user_messages_survive_a_relaunch(quit: bool) {
    let root = tempfile::tempdir().unwrap();
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("one")]).with_gate_at_call(
            0,
            started.clone(),
            release.clone(),
        ),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(root.path(), provider, ids).await;
    let message = user_input(
        ids,
        vec![ContentBlock::Text {
            text: "first".into(),
        }],
    );
    let first = message.execution.run;
    runtime.send_to_seat(message).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let file = runtime
        .write_file_attachment(b"notes".to_vec())
        .await
        .unwrap();
    for text in ["second", "third"] {
        runtime
            .send_to_seat(user_input(
                ids,
                vec![
                    ContentBlock::Text { text: text.into() },
                    ContentBlock::File {
                        artifact: file.clone(),
                        name: format!("{text}.txt"),
                    },
                ],
            ))
            .await
            .unwrap();
    }
    let saved = runtime
        .store_call(move |store| store.pending_messages(Some(ids.project)))
        .await
        .unwrap();
    let queued = runtime
        .queued_seat_messages(Some(ids.project), ids.bravo)
        .unwrap();
    assert_eq!(
        saved
            .iter()
            .map(|row| row.user_message.clone().unwrap())
            .collect::<Vec<_>>(),
        queued
            .iter()
            .map(|queued| queued.message.clone())
            .collect::<Vec<_>>(),
        "what is saved is exactly what waits, in order"
    );

    let relaunch = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("two"),
        text_turn("three"),
    ]));
    let (runtime, root) = if quit {
        runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
        let runtime = busy_seat_runtime_again(root.path(), provider.clone()).await;
        (runtime, root.path())
    } else {
        // The crash: nothing after this point of the first launch survives but its saved rows.
        let artifacts = root.path().join("artifacts");
        copy_dir(&artifacts, &relaunch.path().join("artifacts"));
        let runtime = busy_seat_runtime(relaunch.path(), provider.clone(), ids).await;
        for row in saved {
            runtime
                .store_call(move |store| store.insert_pending_message(&row, None))
                .await
                .unwrap();
        }
        (runtime, relaunch.path())
    };
    runtime
        .open_projects_with_pending_messages(root)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while provider.request_count() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let seen = provider.requests(|requests| {
        requests
            .iter()
            .map(|request| format!("{:?}", request.messages.last().unwrap()))
            .collect::<Vec<_>>()
    });
    assert!(
        seen[0].contains("second") && seen[0].contains("second.txt"),
        "{seen:?}"
    );
    assert!(
        seen[1].contains("third") && seen[1].contains("third.txt"),
        "{seen:?}"
    );
    let store = Store::open(root.join("store.sqlite")).unwrap();
    assert!(
        store
            .pending_messages(Some(ids.project))
            .unwrap()
            .is_empty()
    );
    if quit {
        // A quit is not the user's Stop.
        assert_eq!(
            store
                .run_record(Some(ids.project), first)
                .unwrap()
                .unwrap()
                .state,
            hull_core::RunState::Interrupted
        );
    }
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A seat's run finished and Hull closed before the answer was saved for the teammate who asked.
/// The next launch saves it once, and a later one finds nothing more to do.
#[tokio::test]
async fn an_answer_lost_between_finishing_and_saving_is_delivered_once_after_a_restart() {
    answer_lost_between_finishing_and_saving("Count the beds").await;
}

/// What a request says never decides whether it is answered: one that opens with the words of an
/// automatic reply is still a request, and the answer it brings back is not answered in turn.
#[tokio::test]
async fn a_request_that_opens_like_a_reply_is_still_answered_once_after_a_restart() {
    answer_lost_between_finishing_and_saving(
        "Reply to your message from yesterday and count the beds",
    )
    .await;
}

async fn answer_lost_between_finishing_and_saving(request_text: &str) {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![text_turn(
            "The beds are counted",
        )])),
        ids,
    )
    .await;
    let (_alpha_task, alpha_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
    let request = TaskId::new();
    let id = MessageId::new();
    let pending = hull_store::PendingMessage {
        id,
        seat: ids.bravo,
        work: Some((ids.project, request)),
        from_seat: ids.alpha,
        text: request_text.into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let row = pending.clone();
    let work = hull_core::CreateWorkInput {
        task: request,
        scope: Scope::of_project(ids.project),
        title: request_text.into(),
        outcome: request_text.into(),
        done_condition: Some("Replied".into()),
        owner: ids.bravo,
        input: vec![saved_input(
            id,
            (
                "Alpha (a teammate on this project)",
                "Queue / Alpha",
                request_text,
            ),
        )],
    };
    runtime
        .store_call(move |store| {
            store.insert_pending_message_for_run(
                &row,
                Some((&work, None)),
                (alpha_run, None),
                false,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.finish_run(alpha_run, hull_core::RunState::Completed, ids.alpha, None)
        })
        .await
        .unwrap();
    // Finishing the run is the last thing this launch does; it never saves the answer.
    runtime
        .start_delivery(pending)
        .await
        .unwrap()
        .handle
        .wait_for_completion()
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    // A row the answer does not need is never decoded to deliver it.
    rusqlite::Connection::open(root.path().join("store.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json)
             SELECT run_id,1000,1,?1,created_at,'not a message' FROM transcripts LIMIT 1",
            [MessageId::new().to_string()],
        )
        .unwrap();

    for launch in 0..3 {
        let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Thanks")]));
        let runtime = busy_seat_runtime_again(root.path(), provider.clone()).await;
        runtime
            .open_projects_with_pending_messages(root.path())
            .await
            .unwrap();
        if launch == 0 {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while provider.request_count() < 1 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the answer should reach Alpha");
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let heard = provider.requests(|requests| {
            requests
                .iter()
                .map(|request| format!("{:?}", request.messages))
                .collect::<Vec<_>>()
        });
        // The first relaunch delivers it; every later one has nothing left to deliver.
        assert_eq!(heard.len(), usize::from(launch == 0), "launch {launch}");
        if launch == 0 {
            assert_eq!(
                heard[0].matches("Reply to your message (work").count(),
                1,
                "{heard:?}"
            );
            assert!(heard[0].contains("The beds are counted"), "{heard:?}");
        }
    }
}

/// A final answer reaches its requester once and is not answered back.
#[tokio::test]
async fn an_ordinary_final_answer_is_delivered_once_and_never_echoed() {
    // A seat that says nothing while Alpha waits is asked once before its work fails.
    for (acknowledgement, blank_first) in [("Thanks", false), ("Thanks", true)] {
        ordinary_final_answer_settles_both_seats(acknowledgement, blank_first).await;
    }
}

async fn ordinary_final_answer_settles_both_seats(acknowledgement: &str, blank_first: bool) {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let mut script = vec![text_turn("Forty beds"), text_turn(acknowledgement)];
    if blank_first {
        script.insert(0, text_turn(" "));
    }
    let calls = script.len();
    let provider = Arc::new(ScriptedProvider::new(script));
    let runtime = busy_seat_runtime_with_tools(
        root.path(),
        provider.clone(),
        ids,
        vec![ToolRegistration::project_send_message(ids.project)],
    )
    .await;
    let (_alpha_task, alpha_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
    let (request, id) = (TaskId::new(), MessageId::new());
    let pending = hull_store::PendingMessage {
        id,
        seat: ids.bravo,
        work: Some((ids.project, request)),
        from_seat: ids.alpha,
        text: "Count the beds".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let (row, work) = (
        pending.clone(),
        hull_core::CreateWorkInput {
            task: request,
            scope: Scope::of_project(ids.project),
            title: "Count the beds".into(),
            outcome: "Count the beds".into(),
            done_condition: Some("Replied".into()),
            owner: ids.bravo,
            input: vec![saved_input(
                id,
                (
                    "Alpha (a teammate on this project)",
                    "Queue / Alpha",
                    "Count the beds",
                ),
            )],
        },
    );
    runtime
        .store_call(move |store| {
            store.insert_pending_message_for_run(
                &row,
                Some((&work, None)),
                (alpha_run, None),
                false,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            let said = Message::from_text(Role::Assistant, "Asked Bravo.");
            store.append_transcript(alpha_run, hull_core::AttemptId::FIRST, &said)?;
            store.finish_run(alpha_run, hull_core::RunState::Completed, ids.alpha, None)
        })
        .await
        .unwrap();
    // Alpha served the user, so the chat is unread, and not done while Bravo owes an answer.
    let unread = |done| {
        vec![hull_core::UnreadChat {
            project: Some(ids.project),
            seat: ids.alpha,
            failed: false,
            done,
        }]
    };
    assert_eq!(runtime.unread_chats().await.unwrap(), unread(false));
    runtime.spawn_delivery(pending);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while provider.request_count() < calls {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Alpha should hear the answer");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !runtime.working_seats().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both runs finish");
    assert_eq!(
        runtime
            .work_snapshot(ids.project, request, 100)
            .await
            .unwrap()
            .state,
        hull_core::TaskState::Completed
    );
    // Bravo only answered a teammate, so only Alpha's chat has something for the user.
    assert_eq!(runtime.unread_chats().await.unwrap(), unread(true));
    runtime.mark_chat_seen(ids.alpha).await.unwrap();
    assert!(runtime.unread_chats().await.unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    // Bravo's answer and Alpha's one turn; nothing answers either seat again.
    assert_eq!(provider.request_count(), calls);
    if blank_first {
        let asked = provider.requests(|requests| format!("{:?}", requests[1].messages));
        assert!(asked.contains("someone is still waiting"), "{asked}");
    }
    let heard = provider.requests(|requests| format!("{:?}", requests[calls - 1].messages));
    assert_eq!(heard.matches("Message from Bravo").count(), 1, "{heard}");
    let open: i64 = rusqlite::Connection::open(root.path().join("store.sqlite"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE requester_seat IS NOT NULL AND state<>'completed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(open, 0, "nothing stays open after {acknowledgement:?}");
}

/// A request that arrives while the final answer is being written is not part of that answer. The
/// finished answer goes out first and the request gets a turn of its own.
#[tokio::test]
async fn a_finished_answer_goes_out_before_a_new_request_is_read() {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
    let root = tempfile::tempdir().unwrap();
    let (first_started, first_release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (second_started, second_release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "progress",
                "send_message",
                serde_json::json!({"to":"Alpha", "text":"I have checked the first half.", "no_reply": true, "requires_work": false}),
            ),
            text_turn("Alpha's requested result is ready."),
            text_turn("Charlie's unrelated result is ready."),
        ])
        .with_gate_at_call(1, first_started.clone(), first_release.clone())
        .with_gate_at_call(2, second_started.clone(), second_release.clone()),
    );
    let runtime = busy_seat_runtime_with_tools(
        root.path(),
        provider.clone(),
        ids,
        vec![ToolRegistration::project_send_message(ids.project)],
    )
    .await;
    let charlie = SeatId::new();
    runtime
        .create_seat(ids.project, charlie, "Charlie".into(), "worker".into())
        .await
        .unwrap();

    let alpha_work = runtime
        .queue_seat_message(
            (Some(ids.project), ids.bravo),
            ids.alpha,
            ("Prepare Alpha's report".into(), None),
            None,
            None,
            Settle::No,
        )
        .await
        .unwrap()
        .expect("project delivery creates work");
    first_started.notified().await;
    let charlie_work = runtime
        .queue_seat_message(
            (Some(ids.project), ids.bravo),
            charlie,
            ("Prepare Charlie's independent report".into(), None),
            None,
            None,
            Settle::No,
        )
        .await
        .unwrap()
        .expect("project delivery creates work");
    first_release.notify_one();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while provider.request_count() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the partial update succeeds before the ordinary reply");
    provider.requests(|requests| {
        assert!(
            requests[1].messages.iter().flat_map(Message::content).any(|block| matches!(
                block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { .. })
            )),
            "the partial update must be accepted: {:?}",
            requests[1].messages
        );
    });

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        second_started.notified(),
    )
    .await
    .expect("the unrelated request gets its own follow-up turn");
    assert_eq!(
        runtime
            .work_snapshot(alpha_work.0, alpha_work.1, 16)
            .await
            .unwrap()
            .state,
        hull_core::TaskState::Completed
    );
    assert_eq!(
        runtime
            .work_snapshot(charlie_work.0, charlie_work.1, 16)
            .await
            .unwrap()
            .state,
        hull_core::TaskState::Pending,
        "Alpha's reply must not settle Charlie's fresh request"
    );
    second_release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !runtime.working_seats().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both requests finish");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    })
    .await
    .expect("the two independent requests must finish promptly");
}

/// A notice is read but its reader's answer goes nowhere, and the sender's own answer does not
/// wait for it.
#[tokio::test]
async fn a_notice_that_needs_no_reply_never_wakes_its_sender() {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "notice",
            "send_message",
            serde_json::json!({"to": "Alpha", "text": "The beds moved", "no_reply": true, "requires_work": false, "interrupt": true}),
        ),
        text_turn("Forty beds"),
        text_turn("Forty beds"),
        text_turn("Forty beds"),
        text_turn("Forty beds"),
    ]));
    let runtime = busy_seat_runtime_with_tools(
        root.path(),
        provider.clone(),
        ids,
        vec![ToolRegistration::project_send_message(ids.project)],
    )
    .await;
    let (_alpha_task, alpha_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
    let (request, id) = (TaskId::new(), MessageId::new());
    let pending = hull_store::PendingMessage {
        id,
        seat: ids.bravo,
        work: Some((ids.project, request)),
        from_seat: ids.alpha,
        text: "Count the beds".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let work = hull_core::CreateWorkInput {
        task: request,
        scope: Scope::of_project(ids.project),
        title: "Count the beds".into(),
        outcome: "Count the beds".into(),
        done_condition: Some("Replied".into()),
        owner: ids.bravo,
        input: vec![saved_input(
            id,
            (
                "Alpha (a teammate on this project)",
                "Queue / Alpha",
                "Count the beds",
            ),
        )],
    };
    let row = pending.clone();
    runtime
        .store_call(move |store| {
            store.insert_pending_message_for_run(
                &row,
                Some((&work, None)),
                (alpha_run, None),
                false,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.finish_run(alpha_run, hull_core::RunState::Completed, ids.alpha, None)
        })
        .await
        .unwrap();
    runtime.spawn_delivery(pending);
    let database = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    let count = |sql: &str, seat: SeatId| -> i64 {
        database
            .query_row(sql, [seat.to_string()], |row| row.get(0))
            .unwrap()
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        // Alpha's original task receives the notice and answer without a delivery task.
        while count("SELECT COUNT(*) FROM runs WHERE seat_id=?1", ids.alpha) < 2
            || !runtime.working_seats().is_empty()
            || !runtime.inner.seat_deliveries.lock().unwrap().is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("Alpha hears the notice and the answer");
    assert_eq!(
        count("SELECT COUNT(*) FROM tasks WHERE owner=?1", ids.alpha),
        1
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM runs WHERE seat_id=?1", ids.bravo),
        1
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A teammate's notice and one-way work reach the next request of the turn answering the user,
/// while the message the user queued waits, in Hull chat, a lead's chat and a seat's.
#[tokio::test]
async fn a_notice_reaches_the_turn_answering_the_user() {
    for recipient in ["hull", "lead", "seat"] {
        let root = tempfile::tempdir().unwrap();
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let provider = Arc::new(
            ScriptedProvider::new(vec![
                tool_turn("read", "todo", serde_json::json!({"action":"read"})),
                text_turn("First answer"),
                text_turn("Second answer"),
            ])
            .with_gate_at_call(0, started.clone(), release.clone()),
        );
        let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
        let (project, seat) = match recipient {
            "hull" => (None, runtime.hull_seat_id()),
            "lead" => {
                let project = ids.project;
                let lead = runtime
                    .store_call(move |store| {
                        store.ensure_project_lead(project, SeatId::new(), None)
                    })
                    .await
                    .unwrap()
                    .designation
                    .seat
                    .unwrap();
                (Some(project), lead)
            }
            _ => (Some(ids.project), ids.bravo),
        };
        // The user's request continues a task the seat already has.
        let task = match project {
            Some(project) => {
                let (task, earlier) = begin_requester(&runtime, project, seat).await;
                runtime
                    .store_call(move |store| {
                        store.finish_run(earlier, hull_core::RunState::Completed, seat, None)
                    })
                    .await
                    .unwrap();
                task
            }
            None => TaskId::new(),
        };
        let ask = |text: &str| crate::DeliverSeatMessageInput {
            steer_busy: false,
            seat,
            message: Message::from_text(Role::User, text),
            execution: crate::SeatMessageExecution {
                run: RunId::new(),
                work: project.map(|project| (Scope::of_project(project), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: None,
            },
        };
        let first = runtime.send_to_seat(ask("Where are we?")).await.unwrap();
        started.notified().await;
        for (text, settles) in [
            ("The API changed", Settle::Inform),
            ("Forty beds", Settle::OneWay),
        ] {
            runtime
                .queue_seat_message(
                    (project, seat),
                    ids.alpha,
                    (text.into(), None),
                    None,
                    None,
                    settles,
                )
                .await
                .unwrap();
        }
        until_queued(&runtime, project, seat, 1).await;
        let second = runtime.send_to_seat(ask("And the paths?")).await.unwrap();
        let waiting = runtime.queued_seat_messages(project, seat).unwrap();
        assert_eq!(
            waiting
                .iter()
                .map(|queued| queued.from_user)
                .collect::<Vec<_>>(),
            [true, false],
            "{recipient}: the user's message goes ahead of the teammate's"
        );
        release.notify_one();
        first.wait_for_completion().await.unwrap();
        second.wait_for_completion().await.unwrap();
        let heard = |text: &str| {
            provider.requests(|requests| {
                requests
                    .iter()
                    .map(|request| side_reply::said(&request.messages).matches(text).count())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(heard("The API changed"), [0, 1, 1], "{recipient}");
        assert_eq!(heard("Forty beds"), [0, 1, 1], "{recipient}");
        assert_eq!(heard("And the paths?"), [0, 0, 1], "{recipient}");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

/// A seat whose saved model is missing keeps its messages and says so; choosing a working model
/// starts them in order, once each, without a restart.
#[tokio::test]
async fn messages_wait_for_a_missing_model_and_start_once_one_is_chosen() {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("done"),
        text_turn("done"),
        text_turn("done"),
        text_turn("done"),
    ]));
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    runtime
        .store_call(move |store| {
            store.set_seat_model(
                Some(ids.project),
                ids.bravo,
                hull_core::SeatModelRoute {
                    route_id: "gone".into(),
                    speed: None,
                },
            )
        })
        .await
        .unwrap();
    for text in ["first request", "second request"] {
        let (id, task) = (MessageId::new(), TaskId::new());
        let row = hull_store::PendingMessage {
            id,
            seat: ids.bravo,
            work: Some((ids.project, task)),
            from_seat: ids.alpha,
            text: text.into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let work = hull_core::CreateWorkInput {
            task,
            scope: Scope::of_project(ids.project),
            title: text.into(),
            outcome: text.into(),
            done_condition: Some("Replied".into()),
            owner: ids.bravo,
            input: vec![saved_input(
                id,
                ("Alpha (a teammate on this project)", "Queue / Alpha", text),
            )],
        };
        let saved = row.clone();
        runtime
            .store_call(move |store| store.insert_pending_message(&saved, Some((&work, None))))
            .await
            .unwrap();
        runtime.spawn_delivery(row);
    }
    let settled = || async {
        while !runtime.inner.seat_deliveries.lock().unwrap().is_empty()
            || !runtime.working_seats().is_empty()
        {
            tokio::task::yield_now().await;
        }
    };
    let limit = std::time::Duration::from_secs(10);
    tokio::time::timeout(limit, settled()).await.unwrap();
    assert_eq!(provider.request_count(), 0);
    let attention = |snapshot: hull_core::SeatViewSnapshot| {
        snapshot
            .seats
            .into_iter()
            .find(|seat| seat.seat == ids.bravo)
            .unwrap()
            .attention
    };
    assert_eq!(
        attention(runtime.seat_view_snapshot(ids.project, 10).await.unwrap()),
        hull_core::SeatAttention::NeedsAttention {
            reason: hull_core::AttentionReason::ModelUnavailable
        }
    );
    runtime
        .request_seat_model_change(
            ids.project,
            ids.bravo,
            hull_core::SeatModelRoute {
                route_id: "scripted-route".into(),
                speed: None,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(limit, async {
        loop {
            let waiting = runtime
                .store_call(move |store| store.pending_messages(Some(ids.project)))
                .await
                .unwrap();
            if waiting.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        settled().await;
    })
    .await
    .expect("both messages start without a restart");
    let heard = provider.requests(|requests| {
        requests
            .iter()
            .filter(|request| request.cache_key.as_deref() == Some(&ids.bravo.to_string()))
            .map(|request| {
                request
                    .messages
                    .iter()
                    .flat_map(Message::content)
                    .map(|block| format!("{block:?}"))
                    .collect::<String>()
            })
            .next_back()
            .unwrap()
    });
    let at = |text: &str| {
        assert_eq!(heard.matches(text).count(), 1, "{text}: {heard}");
        heard.find(text).unwrap()
    };
    assert!(at("first request") < at("second request"));
    assert_eq!(
        attention(runtime.seat_view_snapshot(ids.project, 10).await.unwrap()),
        hull_core::SeatAttention::None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// Reopens the runtime on an existing data directory.
async fn busy_seat_runtime_again(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let runtime = test_runtime_with_tools(root, provider, Vec::new());
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

/// A slow load of the first saved message must not let the correction behind it reach the seat
/// first. The first message is near the saved-input size limit, so its load takes far longer
/// than the second's.
#[tokio::test]
async fn a_slow_first_load_still_delivers_messages_in_order() {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("first"),
        text_turn("second"),
    ]));
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    let slow = format!("do A {}", "x".repeat(900_000));
    for text in [slow.as_str(), "broken", "use B instead"] {
        let (id, task) = (MessageId::new(), TaskId::new());
        let row = hull_store::PendingMessage {
            id,
            seat: ids.bravo,
            work: Some((ids.project, task)),
            from_seat: ids.alpha,
            text: text.into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let work = hull_core::CreateWorkInput {
            task,
            scope: Scope::of_project(ids.project),
            title: "Message".into(),
            outcome: text.into(),
            done_condition: Some("Replied".into()),
            owner: ids.bravo,
            input: vec![saved_input(
                id,
                ("Alpha (a teammate on this project)", "Queue / Alpha", text),
            )],
        };
        runtime
            .store_call(move |store| store.insert_pending_message(&row, Some((&work, None))))
            .await
            .unwrap();
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    // The bad input between the two messages must not block the correction.
    let db = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE tasks SET input_json='[]' WHERE outcome='broken'",
            []
        )
        .unwrap(),
        1
    );
    drop(db);
    let runtime = busy_seat_runtime_again(root.path(), provider.clone()).await;
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    // Both messages may reach the first model call if the correction is ready in time.
    let bravo = ids.bravo.to_string();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !provider.requests(|requests| {
            let mut saw_first = false;
            for request in requests
                .iter()
                .filter(|r| r.cache_key.as_deref() == Some(&bravo))
            {
                for block in request
                    .messages
                    .iter()
                    .flat_map(|message| message.content())
                {
                    if let ContentBlock::Text { text } = block {
                        saw_first |= text.contains("do A");
                        if text.contains("use B instead") {
                            assert!(saw_first, "the correction overtook its assignment");
                            return true;
                        }
                    }
                }
            }
            false
        }) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both messages should reach Bravo");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn delegation(
    ids: BusySeat,
    text: &'static str,
    mission: Option<hull_core::MissionId>,
) -> SendSeatMessageInput<'static> {
    SendSeatMessageInput {
        project: Some(ids.project),
        from_seat: ids.alpha,
        to: "Bravo",
        target: Some((ids.project, ids.bravo)),
        name_project: None,
        content: (text.into(), None),
        run: None,
        mission,
        settles: Settle::No,
    }
}

/// A background command outlives its run, so deleting the mission stops the ones serving it,
/// whichever run started them, and leaves the mission run's command for someone else.
#[tokio::test]
async fn deleting_a_mission_stops_the_commands_its_finished_runs_left() {
    use hull_core::{CreateMissionInput, MissionId};
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("started")]));
    let runtime = busy_seat_runtime(root.path(), provider, ids).await;
    let mission = MissionId::new();
    runtime
        .store_call(move |store| {
            store.create_mission(CreateMissionInput {
                project: ids.project,
                mission,
                name: "Mission".into(),
                goal: None,
                done_condition: None,
            })
        })
        .await
        .unwrap();
    let (_, _, work) = runtime
        .send_seat_message(delegation(ids, "wait", Some(mission)))
        .await
        .unwrap()
        .unwrap();
    let (_, task) = work.unwrap();
    let latest = || async {
        runtime
            .store_call(move |store| store.latest_run_for_task(ids.project, task))
            .await
            .unwrap()
    };
    eventually("the mission's run ends", || async {
        latest()
            .await
            .is_some_and(|record| record.state == hull_core::RunState::Completed)
            && runtime.inner.active.lock().unwrap().is_empty()
    })
    .await;
    let run = latest().await.unwrap().context.run;
    let (_, other) = begin_requester(&runtime, ids.project, ids.alpha).await;
    let mut stopped = Vec::new();
    // Each command's seat and run, and the request its wake serves when it has one.
    for (seat, run, serves) in [
        (ids.bravo, run, None),
        (ids.alpha, other, Some(Some(task))),
        (ids.bravo, run, Some(None)),
    ] {
        let command = runtime
            .inner
            .shell_tasks
            .start(
                Some(ids.project),
                (Some(ids.project), seat),
                (run, hull_core::ToolCallId::new()),
                tempfile::tempfile().unwrap(),
                "sleep 300",
                true,
                Vec::new(),
            )
            .unwrap();
        if let Some(task) = serves {
            let id = command.id.clone();
            runtime
                .store_call(move |store| {
                    store.reserve_shell_completion_wake(Some(ids.project), task, seat, run, &id)
                })
                .await
                .unwrap();
        }
        // A worker that ends without recording an outcome must not hold up the delete.
        let cancelled = command.cancellation.clone();
        let worker = tokio::spawn(async move { cancelled.cancelled().await });
        let attached = runtime.inner.shell_tasks.attach(&command.id, worker).await;
        attached.unwrap();
        stopped.push(command.cancellation);
    }
    runtime
        .store_call(move |store| {
            store.finish_run(other, hull_core::RunState::Completed, ids.alpha, None)
        })
        .await
        .unwrap();
    runtime.delete_mission(ids.project, mission).await.unwrap();
    let stopped = stopped.iter().map(|stop| stop.is_cancelled());
    assert_eq!(stopped.collect::<Vec<_>>(), [true, true, false]);
    assert!(!runtime.inner.shell_tasks.seat_waiting(ids.alpha));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A delegated assignment joins an existing mission, its question carries that mission, a
/// foreign or missing mission saves nothing, and the user's delete takes the unfinished work and
/// tells the seat that asked for it.
#[tokio::test]
async fn an_assignment_carries_its_mission_and_rejects_foreign_scope() {
    use hull_core::{CreateMissionInput, MissionId};
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({"question": "Which mission data?", "options": ["Old", "New"]}),
        ),
        text_turn("done"),
        text_turn("noted"),
    ]));
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    let other = ProjectId::new();
    let other_root = tempfile::tempdir().unwrap();
    runtime
        .create_project(other, "Other".into(), other_root.path().to_path_buf())
        .await
        .unwrap();
    let (mission, other_mission) = (MissionId::new(), MissionId::new());
    runtime
        .store_call(move |store| {
            for (project, mission) in [(ids.project, mission), (other, other_mission)] {
                store.create_mission(CreateMissionInput {
                    project,
                    mission,
                    name: "Mission".into(),
                    goal: None,
                    done_condition: None,
                })?;
            }
            Ok(())
        })
        .await
        .unwrap();
    for rejected in [other_mission, MissionId::new()] {
        let sent = runtime
            .send_seat_message(delegation(ids, "scoped", Some(rejected)))
            .await;
        assert_eq!(sent, Err(SendMessageFailure::Scope));
    }
    let tasks = |runtime: &Runtime| {
        let runtime = runtime.clone();
        async move {
            runtime
                .store_call(move |store| store.pending_messages(Some(ids.project)))
                .await
                .unwrap()
                .len()
        }
    };
    assert_eq!(
        tasks(&runtime).await,
        0,
        "a rejected scope saves no message"
    );
    let (_, asking) = begin_requester(&runtime, ids.project, ids.alpha).await;
    let (_, _, work) = runtime
        .send_seat_message(SendSeatMessageInput {
            run: Some((asking, None)),
            ..delegation(ids, "scoped", Some(mission))
        })
        .await
        .unwrap()
        .unwrap();
    let (_, task) = work.unwrap();
    runtime
        .store_call(move |store| {
            store.finish_run(asking, hull_core::RunState::Completed, ids.alpha, None)
        })
        .await
        .unwrap();
    let snapshot = runtime.work_snapshot(ids.project, task, 10).await.unwrap();
    assert_eq!(snapshot.scope.mission(), Some(mission));
    assert_eq!(snapshot.scope.slice(), None);
    assert_eq!(snapshot.owner, ids.bravo);
    let context = crate::DecisionReadContext::for_local_user_including_host(vec![ids.project]);
    let asked = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let page = runtime
                .decision_inbox_page(&context, crate::DecisionInboxFilter::WaitingOnYou, None, 10)
                .await
                .unwrap();
            if let Some(decision) = page.decisions.into_iter().next() {
                break decision;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the mission task's question is recorded");
    assert_eq!(asked.request.origin.task, Some(task));
    assert_eq!(
        asked.request.scope,
        hull_core::DecisionScope::Project(Scope::new(ids.project, Some(mission), None).unwrap())
    );
    let listed = runtime.project_mission_snapshot(ids.project).await.unwrap();
    assert_eq!(
        listed.missions[0]
            .tasks
            .iter()
            .map(|task| (task.id, task.state))
            .collect::<Vec<_>>(),
        [(task, hull_core::MissionTaskState::WaitingOnYou)]
    );
    runtime.delete_mission(ids.project, mission).await.unwrap();
    let listed = runtime.project_mission_snapshot(ids.project).await.unwrap();
    assert!(listed.missions.is_empty());
    let deleted = runtime.work_snapshot(ids.project, task, 10).await.unwrap();
    assert_eq!(deleted.state, hull_core::TaskState::Cancelled);
    let page = runtime
        .decision_inbox_page(&context, crate::DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert!(page.decisions.is_empty());
    let alpha = ids.alpha.to_string();
    eventually("Alpha is told its request was cancelled", || async {
        provider.requests(|requests| {
            requests.iter().any(|request| {
                request.cache_key.as_deref() == Some(alpha.as_str())
                    && side_reply::said(&request.messages).contains("deleted the mission")
            })
        })
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn busy_project_seat_receives_ordered_scope_updates_in_its_next_call() {
    for fail_reader in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (started, release) = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        let provider = Arc::new(
            ScriptedProvider::new(vec![
                tool_turn("read", "todo", serde_json::json!({"action":"read"})),
                if fail_reader {
                    vec![Err(hull_providers::ProviderError::InvalidRequest)]
                } else {
                    text_turn("revised")
                },
                text_turn("recovered"),
                text_turn("done"),
            ])
            .with_gate_at_call(0, started.clone(), release.clone()),
        );
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
        // Changes to the running assignment and new work from the same sender share its next call.
        let (alpha_task, alpha_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
        let running = runtime
            .send_to_seat(user_input(
                ids,
                vec![ContentBlock::Text {
                    text: "prepare the release".into(),
                }],
            ))
            .await
            .unwrap();
        started.notified().await;
        let mut changes = runtime.inner.changes.subscribe();
        let send = async |sender_task, sender_run, args: serde_json::Value| {
            let context = crate::ToolExecutionContext {
                runtime: runtime.clone(),
                run: hull_core::RunContext {
                    run: sender_run,
                    owner: ids.alpha,
                    target: hull_core::RunTarget::Project {
                        project: ids.project,
                        task: sender_task,
                    },
                },
                attempt: hull_core::AttemptId::FIRST,
                assistant_message: MessageId::new(),
                project_root: None,
                tool_round: 0,
                effect: Default::default(),
                code_mode: None,
                code_mode_scope: None,
            };
            let call = hull_core::ToolCall::new(hull_core::ToolCallId::new(), "send_message", args)
                .unwrap();
            crate::tools::messaging::send_message(&runtime, context, &call).await
        };
        let update = serde_json::json!({
            "to": "Bravo", "text": "include migration notes"
        });
        assert!(matches!(
            send(alpha_task, alpha_run, update).await,
            ToolOutcome::Success { .. }
        ));
        runtime
            .store_call(move |store| {
                store.finish_run(alpha_run, hull_core::RunState::Completed, ids.alpha, None)
            })
            .await
            .unwrap();
        let (later_task, later_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
        let correction = serde_json::json!({
            "to": "Bravo", "text": "keep the changelog concise", "no_reply": true,
            "requires_work": true
        });
        let ToolOutcome::Success { content } = send(later_task, later_run, correction).await else {
            panic!("one-way work was rejected")
        };
        let [ContentBlock::Text { text }] = content.as_slice() else {
            panic!("missing receipt")
        };
        let receipt: serde_json::Value = serde_json::from_str(text).unwrap();
        let task: TaskId = serde_json::from_value(receipt["task"].clone()).unwrap();
        runtime
            .store_call(move |store| {
                assert!(store.open_request(task, ids.bravo)?.is_none());
                Ok(())
            })
            .await
            .unwrap();
        // A view rereads the queue only when told to, so joining and leaving it must both say so.
        let mut queued_run_changed = async |run| {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while !matches!(
                    changes.recv().await.unwrap(),
                    crate::RuntimeChange::Run(change) if change.run == run
                ) {}
            })
            .await
            .expect("a queue change should be published");
        };
        let independent = serde_json::json!({
            "to": "Bravo", "text": "audit storage", "no_reply": true, "requires_work": true
        });
        assert!(matches!(
            send(later_task, later_run, independent).await,
            ToolOutcome::Success { .. }
        ));
        until_queued(&runtime, Some(ids.project), ids.bravo, 3).await;
        let queued = runtime
            .queued_seat_messages(Some(ids.project), ids.bravo)
            .unwrap();
        assert!(queued.iter().all(|row| row.steering));
        for message in &queued {
            queued_run_changed(message.run).await;
        }
        release.notify_one();
        for message in &queued {
            queued_run_changed(message.run).await;
        }
        assert_eq!(running.wait_for_completion().await.is_err(), fail_reader);
        eventually("the released assignment starts", || async {
            provider.request_count() >= if fail_reader { 3 } else { 2 }
        })
        .await;
        provider.requests(|requests| {
            if fail_reader {
                // An unsuccessful reader releases its claims without needing a restart.
                assignment_text_blocks(&requests[2], "include migration notes");
            }
            let updates = assignment_text_blocks(&requests[1], "include migration notes");
            assert!(updates.iter().any(|text| text.contains("Alpha")));
            let messages = format!("{:?}", requests[1].messages);
            let first = messages.find("include migration notes").unwrap();
            let second = messages.find("keep the changelog concise").unwrap();
            let third = messages.find("audit storage").unwrap();
            assert!(first < second && second < third, "{messages}");
        });
        if !fail_reader {
            let pending = runtime
                .store_call(move |store| store.pending_messages(Some(ids.project)))
                .await
                .unwrap();
            assert!(pending.iter().all(|message| message.seat != ids.bravo));
        }
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

/// The turn a steered message was sent to ends before reading it, and another message is next.
/// The steered one joins that turn's first call instead of waiting for a turn of its own.
#[tokio::test]
async fn a_steered_message_joins_the_next_turn_when_its_own_ends_first() {
    let root = tempfile::tempdir().unwrap();
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("draft"),
            text_turn("done"),
            text_turn("noted"),
        ])
        .with_gate_at_call(0, started.clone(), release.clone()),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    let input = |text: &str| user_input(ids, vec![ContentBlock::Text { text: text.into() }]);
    let first = input("prepare the release");
    let run = first.execution.run;
    let first = runtime.send_to_seat(first).await.unwrap();
    started.notified().await;
    let _next = runtime.send_to_seat(input("check the logs")).await.unwrap();
    until_queued(&runtime, Some(ids.project), ids.bravo, 1).await;
    let correction = input("keep the changelog concise");
    let queued = correction.execution.run;
    let correction = runtime.send_to_seat(correction).await.unwrap();
    assert!(runtime.steer_queued_seat_message(queued).await.unwrap());
    assert!(runtime.cancel_seat_message(run).await.unwrap());
    assert!(first.wait_for_completion().await.is_err());
    assert!(matches!(
        correction.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    provider.requests(|requests| {
        let next = format!("{:?}", requests[1].messages);
        assert!(next.contains("check the logs"), "{next}");
        assert!(next.contains("keep the changelog concise"), "{next}");
    });
}

#[tokio::test]
async fn an_urgent_instruction_runs_before_waiting_work_without_dropping_it() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("obsolete"),
            text_turn("halted"),
            text_turn("next"),
            text_turn("received"),
        ])
        .with_gate_at_call(0, started.clone(), Default::default()),
    );
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
    let input = |text: &str| user_input(ids, vec![ContentBlock::Text { text: text.into() }]);
    let running = runtime.send_to_seat(input("keep editing")).await.unwrap();
    started.notified().await;
    let later = input("review next week");
    let later_id = later.message.id();
    let waiting = runtime.send_to_seat(later).await.unwrap();
    runtime
        .queue_seat_message(
            (Some(ids.project), ids.bravo),
            ids.alpha,
            ("halt the edit".into(), None),
            None,
            None,
            Settle::Interrupt(crate::tools::messaging::Answer::Owed),
        )
        .await
        .unwrap();
    assert!(matches!(
        running.wait_for_completion().await,
        Err(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled
        ))
    ));
    waiting.wait_for_completion().await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    provider.requests(|requests| {
        let urgent = assignment_text_blocks(&requests[1], "halt the edit");
        assert!(urgent.iter().any(|text| text.contains("Alpha")));
        assert!(
            !requests[1]
                .messages
                .iter()
                .any(|message| message.id() == later_id)
        );
        assert_eq!(
            requests[2..]
                .iter()
                .filter(|request| request
                    .messages
                    .iter()
                    .any(|message| message.id() == later_id))
                .count(),
            1
        );
    });
}

/// A seat busy with a long command gets unrelated requests from Hull chat, another seat and the
/// user. They all reach its next model request, once and in order, and each sender is answered.
#[tokio::test]
async fn unrelated_requests_reach_a_busy_seat_together_and_each_sender_is_answered() {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new()).with_responder(|call, messages| {
            if call == 0 {
                return tool_turn(
                    "build",
                    "shell",
                    serde_json::json!({"command":"touch started; while [ ! -f go ]; do sleep 0.02; done"}),
                );
            }
            let last = messages
                .iter()
                .rev()
                .find(|message| message.role() == Role::User)
                .map(|message| side_reply::said(std::slice::from_ref(message)))
                .unwrap_or_default();
            text_turn(if last.contains("Reply to your message") {
                "noted"
            } else if call == 1 {
                "still building"
            } else if ["check the logs", "count the beds"]
                .iter()
                .any(|asked| last.contains(asked))
            {
                "clean logs, nine beds"
            } else {
                "the build passed"
            })
        }),
    );
    let runtime = busy_seat_shell_runtime(root.path(), provider.clone(), ids).await;
    let (hull, charlie) = (runtime.hull_seat_id(), SeatId::new());
    runtime
        .create_seat(ids.project, charlie, "Charlie".into(), "worker".into())
        .await
        .unwrap();
    let ask = async |from: SeatId, text: &str| {
        let sender = if from == hull {
            None
        } else {
            Some(begin_requester(&runtime, ids.project, from).await.1)
        };
        let (_, task) = runtime
            .queue_seat_message(
                (Some(ids.project), ids.bravo),
                from,
                (text.into(), None),
                sender.map(|run| (run, None, None)),
                None,
                Settle::No,
            )
            .await
            .unwrap()
            .expect("project requests create work");
        if let Some(run) = sender {
            runtime
                .store_call(move |store| {
                    store.finish_run(run, hull_core::RunState::Completed, from, None)
                })
                .await
                .unwrap();
        }
        task
    };
    let build = ask(ids.alpha, "build it").await;
    eventually("the command starts", || async {
        root.path().join("started").exists()
    })
    .await;
    ask(hull, "check the logs").await;
    ask(charlie, "count the beds").await;
    until_queued(&runtime, Some(ids.project), ids.bravo, 2).await;
    assert!(
        runtime
            .queued_seat_messages(Some(ids.project), ids.bravo)
            .unwrap()
            .iter()
            .all(|queued| queued.steering)
    );
    let mut from_user = user_input(
        ids,
        vec![ContentBlock::Text {
            text: "update the notes".into(),
        }],
    );
    from_user.steer_busy = true;
    from_user.execution.work = Some((Scope::of_project(ids.project), build));
    let from_user = runtime.send_to_seat(from_user).await.unwrap();
    assert!(matches!(
        from_user.admitted.await.unwrap(),
        Err(RuntimeError::RunSteered)
    ));
    let heard = |seat: SeatId| {
        let seat = seat.to_string();
        provider.requests(|requests| {
            requests
                .iter()
                .filter(|request| request.cache_key.as_deref() == Some(seat.as_str()))
                .map(|request| side_reply::said(&request.messages))
                .collect::<Vec<_>>()
        })
    };
    // The command belongs to Alpha's request. Nobody else waits for it, however long it runs.
    eventually("both teammates are answered", || async {
        heard(hull).len() == 1 && heard(charlie).len() == 1
    })
    .await;
    assert!(heard(ids.alpha).is_empty());
    std::fs::write(root.path().join("go"), "").unwrap();
    eventually("the first request is answered", || async {
        heard(ids.alpha).len() == 1
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let bravo = heard(ids.bravo);
    for text in ["check the logs", "count the beds", "update the notes"] {
        assert!(!bravo[0].contains(text));
        assert_eq!(bravo[1].matches(text).count(), 1, "{}", bravo[1]);
    }
    assert!(bravo[1].find("check the logs") < bravo[1].find("count the beds"));
    for (seat, answer) in [
        (ids.alpha, "the build passed"),
        (hull, "clean logs, nine beds"),
        (charlie, "clean logs, nine beds"),
    ] {
        let answers = heard(seat);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].matches(answer).count(), 1, "{}", answers[0]);
        assert!(!answers[0].contains("still building"), "{}", answers[0]);
    }
    let store = hull_store::Store::open(root.path().join("store.sqlite")).unwrap();
    assert!(store.unanswered_requests().unwrap().is_empty());
    assert!(store.pending_messages(None).unwrap().is_empty());
    assert!(
        store
            .pending_messages(Some(ids.project))
            .unwrap()
            .is_empty()
    );
}

/// A turn that passes work on keeps only the request it was started for. One that joined it is
/// answered once, by a turn of its own, before the result is back and even if the turn is stopped.
/// Work the user adds to a teammate's turn holds neither.
#[tokio::test]
async fn a_request_that_joined_a_turn_never_waits_for_work_the_turn_passed_on() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Turn {
        ForTheUser,
        ForDora,
        Waiting,
        Cancelled,
        UserJoins,
    }
    for case in [
        Turn::ForTheUser,
        Turn::ForDora,
        Turn::Waiting,
        Turn::Cancelled,
        Turn::UserJoins,
    ] {
        let root = tempfile::tempdir().unwrap();
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let gates: Vec<_> = (0..3)
            .map(|_| {
                (
                    Arc::new(tokio::sync::Notify::new()),
                    Arc::new(tokio::sync::Notify::new()),
                )
            })
            .collect();
        let mut provider =
            ScriptedProvider::new(Vec::new()).with_responder(move |call, messages| {
                let last = side_reply::said(&messages[messages.len() - 1..]);
                if call == 0 {
                    tool_turn("read", "todo", serde_json::json!({"action":"read"}))
                } else if call == 1 {
                    tool_turn(
                        "delegate",
                        "send_message",
                        serde_json::json!({"to":"Charlie", "text":"walk the garden",
                        "on_behalf_of": if case == Turn::ForDora { "Dora" } else { "user" },
                        "wait_for_reply": case == Turn::Waiting}),
                    )
                } else if messages.last().unwrap().role() == Role::Tool {
                    text_turn("asked Charlie")
                } else if last.contains("Reply to your message") && last.contains("roses") {
                    text_turn("the garden has roses")
                } else if last.contains("walk the garden") {
                    text_turn("roses")
                } else if last.contains("how many beds") && !last.contains("Reply to your message")
                {
                    text_turn("five beds")
                } else {
                    text_turn("noted")
                }
            });
        for (call, (started, release)) in gates.iter().enumerate() {
            // The first call, then Charlie's and Bravo's next ones, in either order.
            let call = if call == 0 { 0 } else { call + 1 };
            provider = provider.with_gate_at_call(call, started.clone(), release.clone());
        }
        let provider = Arc::new(provider);
        let runtime = busy_seat_runtime_with_tools(
            root.path(),
            provider.clone(),
            ids,
            vec![ToolRegistration::project_send_message(ids.project)],
        )
        .await;
        let (charlie, dora) = (SeatId::new(), SeatId::new());
        for (seat, name) in [(charlie, "Charlie"), (dora, "Dora")] {
            runtime
                .create_seat(ids.project, seat, name.into(), "worker".into())
                .await
                .unwrap();
        }
        let ask = async |from: SeatId, text: &str| {
            ask_and_finish(&runtime, ids, from, text, hull_core::RunState::Completed).await;
        };
        let mut theirs = None;
        if matches!(case, Turn::ForDora | Turn::UserJoins) {
            let (_, run) = begin_requester(&runtime, ids.project, dora).await;
            theirs = runtime
                .queue_seat_message(
                    (Some(ids.project), ids.bravo),
                    dora,
                    ("check the garden".into(), None),
                    Some((run, None, None)),
                    None,
                    Settle::No,
                )
                .await
                .unwrap();
            runtime
                .store_call(move |store| {
                    store.finish_run(run, hull_core::RunState::Completed, dora, None)
                })
                .await
                .unwrap();
        } else {
            let text = "Where are we?".into();
            drop(
                runtime
                    .send_to_seat(user_input(ids, vec![ContentBlock::Text { text }]))
                    .await
                    .unwrap(),
            );
        }
        gates[0].0.notified().await;
        if case == Turn::UserJoins {
            let text = "how many beds".into();
            let mut input = user_input(ids, vec![ContentBlock::Text { text }]);
            input.steer_busy = true;
            input.execution.work = theirs.map(|(_, task)| (Scope::of_project(ids.project), task));
            drop(runtime.send_to_seat(input).await.unwrap());
        } else {
            ask(ids.alpha, "how many beds").await;
        }
        gates[0].1.notify_one();
        gates[1].0.notified().await;
        gates[2].0.notified().await;
        if case == Turn::Cancelled {
            let run = *runtime
                .inner
                .active
                .lock()
                .unwrap()
                .iter()
                .find(|(_, active)| active.owner == ids.bravo)
                .unwrap()
                .0;
            runtime.cancel(run).await.unwrap();
        }
        let calls = |seat: SeatId| {
            let seat = seat.to_string();
            provider.requests(|requests| {
                requests
                    .iter()
                    .enumerate()
                    .filter(|(_, request)| request.cache_key.as_deref() == Some(seat.as_str()))
                    .map(|(call, request)| (call, side_reply::said(&request.messages)))
                    .collect::<Vec<_>>()
            })
        };
        let helper = calls(charlie)[0].0 - 1;
        gates[3 - helper].1.notify_one();
        // Charlie is still working.
        let (first, held) = if case == Turn::UserJoins {
            (dora, ids.alpha)
        } else {
            (ids.alpha, dora)
        };
        eventually("the request that waits for nothing is answered", || async {
            !calls(first).is_empty()
        })
        .await;
        assert!(calls(held).is_empty(), "{case:?}");
        gates[helper].1.notify_one();
        // A stopped turn is only shown the result.
        eventually("the result comes back", || async {
            let heard = calls(ids.bravo)
                .iter()
                .any(|(_, said)| said.contains("roses"));
            let working = runtime
                .working_seats()
                .contains(&(Some(ids.project), charlie));
            !working
                && (heard || case == Turn::Cancelled)
                && (case != Turn::ForDora || !calls(dora).is_empty())
                && runtime
                    .store_call(|store| store.unanswered_requests())
                    .await
                    .unwrap()
                    .is_empty()
        })
        .await;
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        let answered = match case {
            // The user's addition shared this turn, so its last words answer Dora.
            Turn::UserJoins => vec![(dora, "asked Charlie")],
            Turn::ForDora => vec![(ids.alpha, "five beds"), (dora, "the garden has roses")],
            _ => vec![(ids.alpha, "five beds")],
        };
        for (seat, answer) in answered {
            let heard = calls(seat);
            assert_eq!(heard.len(), 1, "{case:?}: {heard:?}");
            assert!(heard[0].1.contains(answer), "{case:?}: {heard:?}");
            assert_eq!(
                heard[0].1.contains("asked Charlie"),
                case == Turn::UserJoins,
                "{case:?}: {heard:?}"
            );
        }
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        assert!(store.unanswered_requests().unwrap().is_empty(), "{case:?}");
        let left = store.pending_messages(Some(ids.project)).unwrap();
        assert!(left.is_empty(), "{case:?}: {left:?}");
    }
}

/// Work passed on for a request that joined a turn holds that request alone, and a request that
/// joins a turn still waiting for a second result does not get its progress as the answer. A held
/// request stays unfinished until its answer, which still comes when Hull restarts in between.
/// A second request from the same sender, or from a seat of the same name, is told apart by its
/// work ID.
#[tokio::test]
async fn work_passed_on_holds_only_the_request_it_is_for() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Joiner {
        Alpha,
        DoraAgain,
        DorasNamesake,
    }
    for (for_alpha, restart, joiner) in [
        (true, false, Joiner::Alpha),
        (false, false, Joiner::Alpha),
        (true, true, Joiner::Alpha),
        (true, false, Joiner::DoraAgain),
        (true, false, Joiner::DorasNamesake),
    ] {
        let root = tempfile::tempdir().unwrap();
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let gates: Vec<_> = (0..12)
            .map(|_| Arc::new(tokio::sync::Notify::new()))
            .collect();
        let send = |arguments: serde_json::Value| tool_turn("send", "send_message", arguments);
        let read = || tool_turn("read", "todo", serde_json::json!({"action":"read"}));
        let mut provider = ScriptedProvider::new(Vec::new()).with_responder(move |_, messages| {
            let last = side_reply::said(&messages[messages.len() - 1..]);
            if !side_reply::said(messages).contains("Message from Dora") {
                return text_turn(if last.contains("count the beds") {
                    "forty beds"
                } else if last.contains("count the trees") {
                    "six trees"
                } else {
                    "noted"
                });
            }
            let turn = messages
                .iter()
                .filter(|message| message.role() == Role::Assistant)
                .count();
            let beds = serde_json::json!({"to":"Charlie", "text":"count the beds"});
            match (for_alpha, turn) {
                (true, 0) | (false, 3) => read(),
                (true, 1) | (false, 0) => send(beds),
                (true, 2) => {
                    let refused = format!("{:?}", messages.last());
                    assert!(refused.contains("unclear_request"), "{refused}");
                    // A name when it says which request, else the work ID the refusal lists.
                    let named = if joiner == Joiner::Alpha {
                        "alpha".to_owned()
                    } else {
                        let before = &refused[..refused.find("what do we have").unwrap()];
                        before[before.rfind("work ").unwrap() + 5..][..36].to_owned()
                    };
                    send(serde_json::json!({"to":"Charlie", "text":"count the beds",
                            "on_behalf_of": named, "wait_for_reply":true}))
                }
                (true, 3) => text_turn("the garden is fine"),
                (true, _) => text_turn("Alpha has forty beds"),
                (false, 1) => send(serde_json::json!({"to":"Eve", "text":"count the trees"})),
                (false, 2) => text_turn("asked both"),
                (false, 4) => text_turn("still waiting for Eve"),
                (false, 5) => text_turn("nine tools"),
                (false, _) => text_turn("forty beds and six trees"),
            }
        });
        for (call, release) in gates.iter().enumerate() {
            provider = provider.with_gate_at_call(
                call,
                Arc::new(tokio::sync::Notify::new()),
                release.clone(),
            );
        }
        let provider = Arc::new(provider);
        let runtime = busy_seat_runtime_with_tools(
            root.path(),
            provider.clone(),
            ids,
            vec![ToolRegistration::project_send_message(ids.project)],
        )
        .await;
        let (charlie, dora, eve) = (SeatId::new(), SeatId::new(), SeatId::new());
        for (seat, name) in [(charlie, "Charlie"), (dora, "Dora"), (eve, "Eve")] {
            runtime
                .create_seat(ids.project, seat, name.into(), "worker".into())
                .await
                .unwrap();
        }
        let calls = |seat: SeatId| {
            let seat = seat.to_string();
            provider.requests(|requests| {
                requests
                    .iter()
                    .enumerate()
                    .filter(|(_, request)| request.cache_key.as_deref() == Some(seat.as_str()))
                    .map(|(call, request)| (call, side_reply::said(&request.messages)))
                    .collect::<Vec<_>>()
            })
        };
        // Lets the seat's `turn`th call through once it has started.
        let step = async |seat: SeatId, turn: usize| {
            eventually("the seat's next call", || async {
                calls(seat).len() > turn
            })
            .await;
            gates[calls(seat)[turn].0].notify_one();
        };
        let ask = async |from: SeatId, text: &str| {
            ask_and_finish(&runtime, ids, from, text, hull_core::RunState::Completed).await
        };
        let namesake = SeatId::new();
        runtime
            .create_seat(ids.project, namesake, "Dora".into(), "worker".into())
            .await
            .unwrap();
        let joining = match joiner {
            Joiner::Alpha => ids.alpha,
            Joiner::DoraAgain => dora,
            Joiner::DorasNamesake => namesake,
        };
        ask(dora, "survey the garden").await;
        // Alpha asks while Bravo is on its first call, or on the one Charlie's result resumes.
        let joins = if for_alpha { 0 } else { 3 };
        for turn in 0..joins {
            step(ids.bravo, turn).await;
        }
        if !for_alpha {
            step(charlie, 0).await;
        }
        eventually("Bravo is working", || async {
            calls(ids.bravo).len() > joins
        })
        .await;
        let joined = ask(joining, "what do we have").await;
        let (first, second, helper) = if for_alpha {
            (
                (dora, "the garden is fine"),
                (joining, "Alpha has forty beds"),
                charlie,
            )
        } else {
            (
                (ids.alpha, "nine tools"),
                (dora, "forty beds and six trees"),
                eve,
            )
        };
        let resumes = if for_alpha { 4 } else { 6 };
        for turn in joins..resumes {
            step(ids.bravo, turn).await;
        }
        // One sender's two answers reach it one after the other.
        let again = usize::from(first.0 == second.0);
        step(first.0, 0).await;
        eventually("Bravo is idle", || async {
            !runtime
                .working_seats()
                .contains(&(Some(ids.project), ids.bravo))
        })
        .await;
        // The helper is still working.
        assert_eq!(calls(ids.bravo).len(), resumes, "{for_alpha}");
        assert_eq!(calls(second.0).len(), again, "{for_alpha} {joiner:?}");
        let state = async || {
            runtime
                .store_call(move |store| store.work_snapshot(ids.project, joined, 1))
                .await
                .unwrap()
                .state
        };
        if for_alpha {
            assert_eq!(state().await, hull_core::TaskState::Pending);
            let active = runtime
                .store_call(move |store| store.project_active_work(ids.project))
                .await
                .unwrap();
            assert!(active.items.iter().any(|item| item.task == joined));
        }
        if restart {
            // Charlie's turn ends with Hull, so the last answer Bravo gave is all there will be.
            runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
            let runtime = busy_seat_runtime_again(root.path(), provider.clone()).await;
            runtime
                .open_projects_with_pending_messages(root.path())
                .await
                .unwrap();
            step(ids.alpha, 0).await;
            eventually("Alpha is answered after the restart", || async {
                runtime
                    .store_call(move |store| store.work_snapshot(ids.project, joined, 1))
                    .await
                    .unwrap()
                    .state
                    == hull_core::TaskState::Completed
            })
            .await;
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            let heard = calls(ids.alpha);
            assert_eq!(heard.len(), 1, "{heard:?}");
            assert!(heard[0].1.contains("the garden is fine"), "{heard:?}");
            let store = Store::open(root.path().join("store.sqlite")).unwrap();
            assert!(store.unanswered_requests().unwrap().is_empty());
            continue;
        }
        step(helper, 0).await;
        step(ids.bravo, resumes).await;
        step(second.0, again).await;
        eventually("every request is answered", || async {
            runtime
                .store_call(|store| store.unanswered_requests())
                .await
                .unwrap()
                .is_empty()
        })
        .await;
        assert_eq!(
            state().await,
            hull_core::TaskState::Completed,
            "{for_alpha}"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        for (turn, (seat, answer)) in [(0, first), (again, second)] {
            let heard = calls(seat);
            assert_eq!(heard.len(), 1 + again, "{for_alpha} {joiner:?}: {heard:?}");
            assert!(heard[turn].1.contains(answer), "{joiner:?}: {heard:?}");
        }
        assert!(!calls(first.0)[0].1.contains(second.1), "{joiner:?}");
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let left = store.pending_messages(Some(ids.project)).unwrap();
        assert!(left.is_empty(), "{for_alpha}: {left:?}");
    }
}

/// Two busy seats that ask each other for something both get an answer.
#[tokio::test]
async fn two_busy_seats_that_ask_each_other_are_both_answered() {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let gates: Vec<_> = (0..6)
        .map(|_| {
            (
                Arc::new(tokio::sync::Notify::new()),
                Arc::new(tokio::sync::Notify::new()),
            )
        })
        .collect();
    let mut provider = ScriptedProvider::new(Vec::new()).with_responder(|call, messages| {
        let alpha = side_reply::said(messages).contains("work for Alpha");
        match call / 2 {
            0 | 2 => tool_turn("read", "todo", serde_json::json!({"action":"read"})),
            1 => tool_turn(
                "ask",
                "send_message",
                serde_json::json!({
                    "to": if alpha { "Bravo" } else { "Alpha" },
                    "text": if alpha { "a question from Alpha" } else { "a question from Bravo" },
                }),
            ),
            _ => text_turn(if alpha {
                "Alpha says yes"
            } else {
                "Bravo says yes"
            }),
        }
    });
    for (call, (started, release)) in gates.iter().enumerate() {
        provider = provider.with_gate_at_call(call, started.clone(), release.clone());
    }
    let provider = Arc::new(provider);
    let runtime = busy_seat_runtime_with_tools(
        root.path(),
        provider.clone(),
        ids,
        vec![ToolRegistration::project_send_message(ids.project)],
    )
    .await;
    let task = TaskId::new();
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::of_project(ids.project),
            title: "Alpha's work".into(),
            outcome: "Work".into(),
            done_condition: Some("Done".into()),
            owner: ids.alpha,
            input: vec![Message::from_text(Role::User, "Start")],
        })
        .await
        .unwrap();
    for (seat, task, text) in [
        (ids.bravo, ids.task, "work for Bravo"),
        (ids.alpha, task, "work for Alpha"),
    ] {
        let mut input = user_input(ids, vec![ContentBlock::Text { text: text.into() }]);
        input.seat = seat;
        input.execution.work = Some((Scope::of_project(ids.project), task));
        drop(runtime.send_to_seat(input).await.unwrap());
    }
    // Both turns read, ask and read again together, so each question joins the other's turn.
    for pair in gates.chunks(2) {
        pair[0].0.notified().await;
        pair[1].0.notified().await;
        pair[0].1.notify_one();
        pair[1].1.notify_one();
    }
    let answers = |seat: SeatId, answer: &str| {
        let seat = seat.to_string();
        provider.requests(|requests| {
            requests
                .iter()
                .rev()
                .find(|request| request.cache_key.as_deref() == Some(seat.as_str()))
                .map_or(0, |request| {
                    side_reply::said(&request.messages)
                        .matches(&format!(":\n\n{answer}"))
                        .count()
                })
        })
    };
    eventually("both are answered", || async {
        answers(ids.alpha, "Bravo says yes") == 1 && answers(ids.bravo, "Alpha says yes") == 1
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(answers(ids.alpha, "Bravo says yes"), 1);
    assert_eq!(answers(ids.bravo, "Alpha says yes"), 1);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    assert!(store.unanswered_requests().unwrap().is_empty());
    assert!(
        store
            .pending_messages(Some(ids.project))
            .unwrap()
            .is_empty()
    );
}

/// A request whose sender was stopped does not keep the sender's next one, answered by the same
/// turn, from waking it. Two live requests answered by one reply show once in Delivered, and a
/// later reply with the same words shows on its own.
#[tokio::test]
async fn a_live_request_is_answered_beside_one_whose_sender_was_stopped() {
    for first in [
        hull_core::RunState::Cancelled,
        hull_core::RunState::Completed,
    ] {
        let root = tempfile::tempdir().unwrap();
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let (started, release) = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        let provider = Arc::new(
            ScriptedProvider::new(vec![
                tool_turn("read", "todo", serde_json::json!({"action":"read"})),
                text_turn("both are done"),
                text_turn("noted"),
                text_turn("both are done"),
                text_turn("noted"),
            ])
            .with_gate_at_call(0, started.clone(), release.clone()),
        );
        let runtime = busy_seat_runtime(root.path(), provider.clone(), ids).await;
        // A stopped sender's requests come from a turn each. Live ones come from one turn, so one
        // reply covers them.
        let turn = match first {
            hull_core::RunState::Cancelled => None,
            _ => Some(begin_requester(&runtime, ids.project, ids.alpha).await.1),
        };
        let ask = async |text: &str, end| {
            let Some(run) = turn else {
                return ask_and_finish(&runtime, ids, ids.alpha, text, end).await;
            };
            runtime
                .queue_seat_message(
                    (Some(ids.project), ids.bravo),
                    ids.alpha,
                    (text.into(), None),
                    Some((run, None, None)),
                    None,
                    Settle::No,
                )
                .await
                .unwrap()
                .expect("project requests create work")
                .1
        };
        let earlier = ask("the earlier one", first).await;
        started.notified().await;
        let live = ask("the live one", hull_core::RunState::Completed).await;
        if let Some(run) = turn {
            runtime
                .store_call(move |store| store.finish_run(run, first, ids.alpha, None))
                .await
                .unwrap();
        }
        release.notify_one();
        let alpha = ids.alpha.to_string();
        let woken = || {
            provider.requests(|requests| {
                requests
                    .iter()
                    .filter(|request| request.cache_key.as_deref() == Some(alpha.as_str()))
                    .map(|request| side_reply::said(&request.messages))
                    .collect::<Vec<_>>()
            })
        };
        let idle =
            || async { !woken().is_empty() && runtime.inner.active.lock().unwrap().is_empty() };
        eventually("Alpha is woken", idle).await;
        assert_eq!(woken().len(), 1);
        assert!(woken()[0].contains("both are done"), "{}", woken()[0]);
        let end = hull_core::RunState::Completed;
        let again = ask_and_finish(&runtime, ids, ids.alpha, "once more", end).await;
        eventually("Alpha is woken again", || async {
            woken().len() == 2 && runtime.inner.active.lock().unwrap().is_empty()
        })
        .await;
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        if first == hull_core::RunState::Cancelled {
            continue;
        }
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        for task in [earlier, live, again] {
            store.accept_task(task, hull_core::Actor::User).unwrap();
        }
        let delivered = |limit| {
            let page = store.project_completed_work(ids.project, limit).unwrap();
            let shown: Vec<_> = page.items.iter().map(|item| item.task).collect();
            (shown, page.has_more)
        };
        assert_eq!(delivered(10), (vec![again, live], false));
        assert_eq!(delivered(1), (vec![again], true));
        // Clearing the shared row does not bring its other request forward, and undo restores it.
        let shared = store
            .project_completed_work(ids.project, 10)
            .unwrap()
            .items
            .remove(1);
        let dismissal = std::collections::HashSet::from([hull_core::WorkDismissalIdentity {
            work_id: shared.task.to_string(),
            revision: shared.task_revision,
        }]);
        let kind = hull_core::WorkDismissalKind::Delivered;
        for (dismissed, shown) in [(true, vec![again]), (false, vec![again, live])] {
            store
                .set_work_dismissals(Some(ids.project), &dismissal, kind, dismissed)
                .unwrap();
            assert_eq!(delivered(10), (shown, false));
        }
    }
}

/// A seat's own turn asks Bravo for something, then ends as `end`.
pub(super) async fn ask_and_finish(
    runtime: &Runtime,
    ids: BusySeat,
    from: SeatId,
    text: &str,
    end: hull_core::RunState,
) -> TaskId {
    let (_, run) = begin_requester(runtime, ids.project, from).await;
    let (_, task) = runtime
        .queue_seat_message(
            (Some(ids.project), ids.bravo),
            from,
            (text.into(), None),
            Some((run, None, None)),
            None,
            Settle::No,
        )
        .await
        .unwrap()
        .expect("project requests create work");
    runtime
        .store_call(move |store| store.finish_run(run, end, from, None))
        .await
        .unwrap();
    task
}

/// A question withdrawn after shutdown still tells the requester why its work stopped on reopen.
#[tokio::test]
async fn withdrawn_question_is_answered_after_restart() {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn(
                "ask",
                "project.ask_user",
                serde_json::json!({"question": "Which logs?", "options": ["Old", "New"]}),
            ),
            text_turn("acknowledged"),
        ]));
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let runtime = busy_seat_runtime_with_tools(
            root.path(),
            provider.clone(),
            ids,
            vec![ToolRegistration::project_file_read(ids.project)],
        )
        .await;
        let (_alpha_task, alpha_run) = begin_requester(&runtime, ids.project, ids.alpha).await;
        runtime
            .queue_seat_message(
                (Some(ids.project), ids.bravo),
                ids.alpha,
                ("check the logs".into(), None),
                Some((alpha_run, None, None)),
                None,
                Settle::No,
            )
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.finish_run(alpha_run, hull_core::RunState::Completed, ids.alpha, None)
            })
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while provider.request_count() < 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the worker asks the question");
        let context = crate::DecisionReadContext::for_local_user_including_host(vec![ids.project]);
        let decision = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let page = runtime
                    .decision_inbox_page(
                        &context,
                        crate::DecisionInboxFilter::WaitingOnYou,
                        None,
                        10,
                    )
                    .await
                    .unwrap();
                if let Some(decision) = page.decisions.first() {
                    break decision.request.id;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the question reaches the Inbox");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        hull_store::Store::open(root.path().join("store.sqlite"))
            .unwrap()
            .withdraw_decision(decision, ids.bravo, Some(ids.project), "The logs are gone.")
            .unwrap();
        let runtime = busy_seat_runtime_again(root.path(), provider.clone()).await;
        runtime
            .open_projects_with_pending_messages(root.path())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while provider.request_count() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the requester hears the withdrawal after restart");
        let heard = provider.requests(|requests| format!("{:?}", requests[1].messages));
        assert!(heard.contains("The logs are gone."), "{heard}");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    })
    .await
    .expect("the withdrawal recovery completes promptly");
}

async fn busy_seat_shell_runtime(
    root: &Path,
    provider: Arc<ScriptedProvider>,
    ids: BusySeat,
) -> Runtime {
    let environment = crate::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let (route, adapter) = test_route_and_provider(provider);
    let runtime = Runtime::new_with_tools(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        None,
        vec![route],
        vec![adapter],
        vec![ToolRegistration::project_shell(ids.project)],
        Some(environment),
    )
    .unwrap();
    set_up_busy_seat(&runtime, root, ids).await;
    // The scheduler delivers a project's shell wake once its host context is open.
    runtime
        .register_host_project_context(root, ids.project)
        .await
        .unwrap();
    runtime
}

/// Alpha's request joins Dora's turn, which starts a command for it. Dora is answered at once and
/// Alpha by the command's own turn, even when a later turn of Dora's stops the command.
async fn a_command_for_a_request_that_joined(stopped_later: bool) {
    let root = tempfile::tempdir().unwrap();
    let ids = BusySeat {
        project: ProjectId::new(),
        alpha: SeatId::new(),
        bravo: SeatId::new(),
        task: TaskId::new(),
    };
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let turns = std::sync::atomic::AtomicUsize::new(0);
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |_, messages| {
                // Only Bravo has heard from Dora.
                if !side_reply::said(messages).contains("Message from Dora") {
                    return text_turn("noted");
                }
                let start = |named: Option<&str>| {
                    let mut arguments = serde_json::json!({"action":"start","wake_on_exit":true,
                        "command":"echo run >> runs; while [ ! -f go ]; do sleep 0.02; done; echo $((6*7)) beds"});
                    if let Some(named) = named {
                        arguments["on_behalf_of"] = named.into();
                    }
                    tool_turn("count", "shell", arguments)
                };
                match turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                    0 => tool_turn("read", "todo", serde_json::json!({"action":"read"})),
                    1 => start(None),
                    2 => {
                        let refused = format!("{:?}", messages.last());
                        assert!(refused.contains("unclear_request"), "{refused}");
                        start(Some("Alpha"))
                    }
                    3 => text_turn("the garden is fine"),
                    4 if stopped_later => {
                        let result = messages
                            .iter()
                            .filter(|message| message.role() == Role::Tool)
                            .map(|message| format!("{message:?}"))
                            .find(|result| result.contains("task_id"))
                            .unwrap();
                        let id: String = result[result.find("task_id").unwrap() + 7..]
                            .chars()
                            .skip_while(|character| !character.is_ascii_hexdigit())
                            .take(36)
                            .collect();
                        let arguments = serde_json::json!({"action":"cancel","task_id":id});
                        tool_turn("stop", "shell", arguments)
                    }
                    5 if stopped_later => text_turn("stopped it"),
                    _ if stopped_later => text_turn("the count was stopped"),
                    _ => {
                        let heard = format!("{messages:?}");
                        assert!(heard.contains("42 beds"), "{heard}");
                        text_turn("Alpha has 42 beds")
                    }
                }
            })
            .with_gate_at_call(0, started.clone(), release.clone()),
    );
    let runtime = busy_seat_shell_runtime(root.path(), provider.clone(), ids).await;
    let dora = SeatId::new();
    runtime
        .create_seat(ids.project, dora, "Dora".into(), "worker".into())
        .await
        .unwrap();
    let ask = async |from: SeatId, text: &str| {
        ask_and_finish(&runtime, ids, from, text, hull_core::RunState::Completed).await
    };
    let heard = |seat: SeatId| {
        let seat = seat.to_string();
        provider.requests(|requests| {
            requests
                .iter()
                .filter(|request| request.cache_key.as_deref() == Some(seat.as_str()))
                .map(|request| side_reply::said(&request.messages))
                .collect::<Vec<_>>()
        })
    };
    ask(dora, "check the garden").await;
    started.notified().await;
    let joined = ask(ids.alpha, "how many beds").await;
    release.notify_one();
    eventually("Dora is answered while the command runs", || async {
        !heard(dora).is_empty() && runtime.inner.active.lock().unwrap().is_empty()
    })
    .await;
    assert!(heard(ids.alpha).is_empty());
    let state = async || {
        runtime
            .store_call(move |store| store.work_snapshot(ids.project, joined, 1))
            .await
            .unwrap()
            .state
    };
    assert_eq!(state().await, hull_core::TaskState::Pending);
    if stopped_later {
        ask(dora, "stop that").await;
    } else {
        std::fs::write(root.path().join("go"), "").unwrap();
    }
    eventually("Alpha is answered", || async {
        !heard(ids.alpha).is_empty()
            && heard(dora).len() == 1 + usize::from(stopped_later)
            && state().await == hull_core::TaskState::Completed
    })
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let answer = if stopped_later {
        "the count was stopped"
    } else {
        "Alpha has 42 beds"
    };
    let alpha = heard(ids.alpha);
    assert_eq!(alpha.len(), 1, "{alpha:?}");
    assert!(alpha[0].contains(answer), "{alpha:?}");
    assert!(!alpha[0].contains("the garden is fine"), "{alpha:?}");
    let ran = std::fs::read_to_string(root.path().join("runs")).unwrap();
    assert_eq!(ran.lines().count(), 1);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    assert!(store.unanswered_requests().unwrap().is_empty());
}

/// A request is not answered by the interim text of a turn that left a command running. The turn
/// the command's exit wakes answers it, once. A command started for a request that joined the turn
/// is waited for by that request alone.
#[tokio::test]
async fn a_request_waits_for_the_command_its_turn_left_running() {
    for stopped_later in [false, true] {
        a_command_for_a_request_that_joined(stopped_later).await;
    }
    for (from_hull, stop) in [(false, false), (true, false), (false, true)] {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn(
                "build",
                "shell",
                serde_json::json!({"action":"start","wake_on_exit":true,"command":"while [ ! -f go ]; do sleep 0.02; done"}),
            ),
            text_turn("started, waiting"),
            text_turn("the build passed"),
            text_turn("thanks"),
        ]));
        let ids = BusySeat {
            project: ProjectId::new(),
            alpha: SeatId::new(),
            bravo: SeatId::new(),
            task: TaskId::new(),
        };
        let runtime = busy_seat_shell_runtime(root.path(), provider.clone(), ids).await;
        let sender = if from_hull {
            runtime.hull_seat_id()
        } else {
            ids.alpha
        };
        let requester_run = if from_hull {
            None
        } else {
            Some(begin_requester(&runtime, ids.project, ids.alpha).await.1)
        };
        runtime
            .queue_seat_message(
                (Some(ids.project), ids.bravo),
                sender,
                ("build it".into(), None),
                requester_run.map(|run| (run, None, None)),
                None,
                Settle::No,
            )
            .await
            .unwrap();
        if let Some(run) = requester_run {
            runtime
                .store_call(move |store| {
                    store.finish_run(run, hull_core::RunState::Completed, ids.alpha, None)
                })
                .await
                .unwrap();
        }
        let within = std::time::Duration::from_secs(20);
        tokio::time::timeout(within, async {
            while provider.request_count() < 2 || !runtime.inner.active.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            runtime.has_outstanding_work(),
            "update must wait for the detached command"
        );
        assert_eq!(runtime.working_seats(), [(Some(ids.project), ids.bravo)]);
        if stop {
            runtime.stop_seat(ids.project, ids.alpha).await.unwrap();
            assert!(
                runtime
                    .background_run(ids.project, Some(ids.bravo))
                    .is_some()
            );
            runtime.stop_project(ids.project).await.unwrap();
            assert!(runtime.background_run(ids.project, None).is_none());
            assert!(runtime.working_seats().is_empty());
            std::fs::write(root.path().join("go"), "").unwrap();
            runtime
                .queue_seat_message(
                    (Some(ids.project), ids.bravo),
                    ids.bravo,
                    ("new request".into(), None),
                    None,
                    None,
                    Settle::No,
                )
                .await
                .unwrap();
            tokio::time::timeout(within, async {
                while provider.request_count() < 3 || runtime.has_outstanding_work() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            assert_eq!(provider.request_count(), 3);
            continue;
        }
        std::fs::write(root.path().join("go"), "").unwrap();
        tokio::time::timeout(within, async {
            while provider.request_count() < 4 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert_eq!(
            provider.request_count(),
            4,
            "one reply, from the later turn"
        );
        provider.requests(|requests| {
            let reply = format!("{:?}", requests[3].messages);
            assert_eq!(reply.matches("Reply to your message").count(), 1, "{reply}");
            assert!(reply.contains("the build passed"), "{reply}");
            assert!(!reply.contains("started, waiting"), "{reply}");
        });
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        assert!(store.unanswered_requests().unwrap().is_empty());
        let work = store.project_work_page(ids.project, None, 10).unwrap();
        let titles: Vec<_> = work
            .items
            .iter()
            .filter(|item| item.owner == Some(ids.bravo))
            .map(|item| item.title.as_str())
            .collect();
        assert_eq!(
            titles,
            ["build it"],
            "the completion resumes the original request"
        );
    }
}
