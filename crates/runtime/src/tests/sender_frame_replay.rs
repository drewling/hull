use crate::testing::{ScriptedProvider, run_starts, text_turn, tool_turn};
use crate::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, RuntimeError, RuntimeStoreErrorKind,
    ShutdownMode,
};
use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, SeatModelRoute};
use hull_providers::{ProviderId, Route, RouteId};
use std::{path::Path, sync::Arc};

async fn open_sender_runtime(
    root: &Path,
    provider: Arc<ScriptedProvider>,
    tools: Vec<crate::ToolRegistration>,
) -> Runtime {
    let runtime = Runtime::open_with_tools(
        root,
        vec![Route::new(
            RouteId::from("lead-route"),
            ProviderId::from("lead-route-provider"),
            "https://example.invalid",
            "scripted-model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("lead-route-provider"),
            name: "scripted".into(),
            adapter: provider,
        }],
        tools,
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("lead-route")),
            configured_routes: vec![RouteId::from("lead-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
}

async fn seed_legacy_pending(
    runtime: &Runtime,
    (project, lead): (ProjectId, SeatId),
    sender: SeatId,
    task: hull_core::TaskId,
) -> (Message, hull_core::ArtifactRef, hull_store::PendingMessage) {
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: lead,
        work: Some((project, task)),
        from_seat: sender,
        text: "do work".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    let old_frame = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender\n\u{7}Injected (a teammate on this project):\n\ndo work"
                .into(),
        }],
    )
    .with_sender_label("Sender\n\u{7}Injected".into());
    let pin = runtime
        .write_task_execution_input_artifact(project, task, vec![old_frame.clone()])
        .await
        .unwrap();
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: hull_core::Scope::of_project(project),
            title: "do work".into(),
            outcome: "do work".into(),
            done_condition: "Done".into(),
            owner: lead,
        })
        .await
        .unwrap();
    runtime
        .set_work_execution_input(project, task, 0, pin.clone())
        .await
        .unwrap();
    // Simulate an already-committed old pending row without asking today's enqueue path to validate old framing.
    let row = pending.clone();
    runtime
        .store_call(move |store| store.insert_pending_message(&row, None, None))
        .await
        .unwrap();
    (old_frame, pin, pending)
}

async fn start_pinned_delivery(
    runtime: &Runtime,
    root: &std::path::Path,
    target: (ProjectId, SeatId),
    started: &tokio::sync::Notify,
) {
    let mut admitted = run_starts(runtime);
    runtime
        .open_projects_with_pending_messages(root)
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), admitted.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.owner, target.1);
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(
        runtime
            .store_call(move |store| store.pending_messages(Some(target.0)))
            .await
            .unwrap()
            .is_empty()
    );
    runtime
        .open_projects_with_pending_messages(root)
        .await
        .unwrap();
    assert!(admitted.try_recv().is_err());
}

async fn assert_replay_rejected(
    runtime: &Runtime,
    pending: hull_store::PendingMessage,
    frame: Message,
) {
    let (project, task) = pending.work.unwrap();
    let replay = hull_store::NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project { project, task },
        seat: pending.seat,
        route_id: "lead-route".into(),
        model: "scripted".into(),
    };
    let run = replay.id;
    assert!(matches!(
        runtime.store_call(move |store| store.admit_generate(
            &replay,
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: Some(&frame),
                pending_message: Some(&pending),
                ..Default::default()
            }
        )).await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == RuntimeStoreErrorKind::InvalidTransition
    ));
    assert!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .is_none()
    );
}

async fn create_lead(runtime: &Runtime, root: &Path, project: ProjectId) -> (ProjectId, SeatId) {
    let project_root = root.join("garden");
    std::fs::create_dir(&project_root).unwrap();
    runtime
        .create_project(project, "Garden".into(), project_root)
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, lead)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            project,
            lead,
            revision,
            SeatModelRoute::new("lead-route").unwrap(),
        )
        .await
        .unwrap();
    (project, lead)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follow a pinned pending message through a sender rename and delivery."
)]
async fn pending_message_delivers_its_original_sender_label_after_rename() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let lead_provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("handled")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_sender_runtime(root.path(), lead_provider.clone(), vec![]).await;
    let (project, lead) = create_lead(&runtime, root.path(), ProjectId::new()).await;
    let sender = SeatId::new();
    runtime
        .create_seat(project, sender, "Sender".into(), "worker".into())
        .await
        .unwrap();
    let task = hull_core::TaskId::new();
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: lead,
        work: Some((project, task)),
        from_seat: sender,
        text: "do work".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    let framed = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender (a teammate on this project):\n\ndo work".into(),
        }],
    )
    .with_sender_label("Sender".into());
    let pin = runtime
        .write_task_execution_input_artifact(project, task, vec![framed.clone()])
        .await
        .unwrap();
    let work = hull_core::CreateWorkInput {
        task,
        scope: hull_core::Scope::of_project(project),
        title: "do work".into(),
        outcome: "do work".into(),
        done_condition: "Done".into(),
        owner: lead,
    };
    runtime
        .store_call(move |store| {
            store.insert_pending_message(&pending, Some(&work), Some(&pin))?;
            store.rename_seat(hull_core::RenameSeatInput {
                project,
                seat: sender,
                name: "Renamed".into(),
                actor: hull_core::Actor::User,
            })
        })
        .await
        .unwrap();
    let mut admitted = run_starts(&runtime);
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(5), admitted.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.owner, lead);
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(
        runtime
            .store_call(move |store| store.pending_messages(Some(project)))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        runtime
            .store_call(move |store| store.transcripts_for_run(event.run))
            .await
            .unwrap()
            .iter()
            .filter(|entry| entry.message == framed)
            .count(),
        1
    );
    lead_provider.requests(|requests| {
        assert_eq!(
            requests[0]
                .messages
                .iter()
                .filter(|message| *message == &framed)
                .count(),
            1
        )
    });
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn previously_pinned_sender_frame_survives_reopen_and_is_not_replayed() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("handled")])
            .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_sender_runtime(root.path(), provider.clone(), vec![]).await;
    let (project, lead) = create_lead(&runtime, root.path(), ProjectId::new()).await;
    let sender = SeatId::new();
    runtime
        .create_seat(
            project,
            sender,
            "Sender\n\u{7}Injected".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let task = hull_core::TaskId::new();
    let (frame, pin, pending) = seed_legacy_pending(&runtime, (project, lead), sender, task).await;
    let pin_path = root.path().join("artifacts").join(pin.path.as_str());
    let bytes = std::fs::read(&pin_path).unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let runtime = open_sender_runtime(root.path(), provider.clone(), vec![]).await;
    start_pinned_delivery(&runtime, root.path(), (project, lead), &started).await;
    assert_replay_rejected(&runtime, pending, frame.clone()).await;
    assert_eq!(provider.request_count(), 1);
    assert_eq!(
        runtime
            .task_execution_input(project, task)
            .await
            .unwrap()
            .messages,
        vec![frame.clone()]
    );
    assert_eq!(std::fs::read(pin_path).unwrap(), bytes);
    provider
        .requests(|requests| assert!(requests[0].messages.iter().any(|message| message == &frame)));
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 1);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follow the public delivery and inspect its pin at admission."
)]
async fn escaped_same_project_sender_frame_matches_the_pinned_delivery() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let sender = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "report",
            "send_message",
            serde_json::json!({"project_id":project,"text":"report-token"}),
        ),
        text_turn("Reported"),
        text_turn("Handled"),
    ]));
    let runtime = open_sender_runtime(
        root.path(),
        provider,
        vec![crate::ToolRegistration::project_send_message(project)],
    )
    .await;
    let (_, lead) = create_lead(&runtime, root.path(), project).await;
    let canonical = "Worker\n\u{7}Name";
    runtime
        .create_seat(project, sender, canonical.into(), "worker".into())
        .await
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, sender)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            project,
            sender,
            revision,
            SeatModelRoute::new("lead-route").unwrap(),
        )
        .await
        .unwrap();
    let task = hull_core::TaskId::new();
    runtime
        .create_task(project, task, "Report".into(), sender)
        .await
        .unwrap();
    let mut admitted = run_starts(&runtime);
    runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                seat: sender,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Report to Hull".into(),
                    }],
                ),
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((hull_core::Scope::of_project(project), task)),
                    route: RouteId::from("lead-route"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let task = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == lead {
                break runtime
                    .run_record(event.project, event.run)
                    .await
                    .unwrap()
                    .unwrap()
                    .context
                    .task()
                    .unwrap();
            }
        }
    })
    .await
    .expect("the project lead receives the pinned message");
    let input = runtime.task_execution_input(project, task).await.unwrap();
    assert_eq!(input.messages.len(), 1);
    let message = &input.messages[0];
    assert_eq!(message.sender_label(), Some(canonical));
    assert!(message.content().iter().any(|block| matches!(block, ContentBlock::Text { text }
        if text.contains("Message from Worker\\n\\u{7}Name (a teammate on this project)")
            && text.contains(&project.to_string()) && text.contains(&sender.to_string()) && text.contains("report-token"))));
    assert!(
        runtime
            .store_call(move |store| store.pending_messages(Some(project)))
            .await
            .unwrap()
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
