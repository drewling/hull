use futures_util::stream;
use hull_core::{
    Actor, ArtifactRef, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, WakeDispatchInput, WakeDispatchOutcome,
    WakeUnavailableReason, WorkExecutionInputV1,
};
use hull_store::{CreateWorkInput, Store};
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

struct WakeProvider {
    calls: AtomicUsize,
    received: Arc<Mutex<Vec<Message>>>,
}

impl Provider for WakeProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.received.lock().unwrap() = request.messages().to_vec();
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("wake executor result".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct Harness {
    _root: tempfile::TempDir,
    runtime: Runtime,
    project: ProjectId,
    task: TaskId,
    target: SeatId,
    route: RouteId,
    provider: Arc<WakeProvider>,
    wake: hull_store::WakeIntent,
    input: Message,
}

#[allow(clippy::too_many_lines)]
async fn harness(with_input: bool) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let first_seat = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("wake-test-route");
    let provider_id = ProviderId::from("wake-test-provider");
    let provider = Arc::new(WakeProvider {
        calls: AtomicUsize::new(0),
        received: Arc::new(Mutex::new(Vec::new())),
    });
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "wake-test-model",
            None,
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
            DisclosureApprovals::from_iter([DisclosureCategory::Project]),
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Wake test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Wake dispatch test".into(),
            root: None,
        })
        .await
        .unwrap();
    for (seat, name) in [(first_seat, "First"), (target, "Target")] {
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

    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Write a result".into(),
                outcome: "A generated result".into(),
                done_condition: "The generated result is available".into(),
                first_obligation: obligation,
                owner: first_seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let input = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Explicit authored wake input".into(),
        }],
    );
    if with_input {
        let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
            version: 1,
            messages: vec![input.clone()],
        })
        .unwrap();
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap(),
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".into()),
        };
        write_artifact(&root.path().join("artifacts"), &artifact, &bytes);
        runtime
            .submit(RuntimeCommand::SetWorkExecutionInput {
                command_id: CommandId::new(),
                project,
                task,
                actor: Actor::User,
                expected_revision: 0,
                input: artifact,
            })
            .await
            .unwrap();
    }

    let holder = "wake-test-first-owner".to_owned();
    let first_owner = runtime
        .acquire_owner(
            first_seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::HandoffWork {
            command_id: CommandId::new(),
            task,
            source: obligation,
            successor: QueueItemId::new(),
            from_owner: first_seat,
            to_owner: target,
            fence: first_owner.fence,
        })
        .await
        .unwrap();
    runtime
        .release_owner(first_owner.fence, holder)
        .await
        .unwrap();
    let wake = runtime
        .pending_wakes_due(project, Timestamp::from_utc(chrono::Utc::now()), 8)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();

    Harness {
        _root: root,
        runtime,
        project,
        task,
        target,
        route,
        provider,
        wake,
        input,
    }
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn dispatch_input(h: &Harness) -> WakeDispatchInput {
    WakeDispatchInput {
        project: h.project,
        wake: h.wake.clone(),
        claim_command_id: CommandId::new(),
        generate_command_id: CommandId::new(),
        holder: format!("runtime:wake:{}", h.wake.id),
        now: Timestamp::from_utc(chrono::Utc::now()),
        expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(30)),
        route: h.route.clone(),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/wake-test.toml").unwrap(),
            ContentHash::sha256(b"wake route"),
        ),
        effort: Some(hull_providers::ProviderEffort::Low),
        max_output_tokens: Some(32),
    }
}

#[tokio::test]
async fn missing_execution_input_is_unavailable_before_wake_claim() {
    let h = harness(false).await;
    let input = dispatch_input(&h);
    let outcome = h.runtime.dispatch_wake(input.clone()).await.unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Unavailable {
            reason: WakeUnavailableReason::MissingWorkInput,
            ..
        }
    ));
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 0);
    let claim = h
        .runtime
        .claim_wake(
            input.claim_command_id,
            h.project,
            h.wake.id,
            input.holder.clone(),
            input.now,
            input.expires_at,
        )
        .await
        .unwrap();
    h.runtime
        .release_owner(claim.lease.fence, input.holder)
        .await
        .unwrap();
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn wake_dispatch_uses_authored_input_and_claimed_owner_fence() {
    let h = harness(true).await;
    let before = h
        .runtime
        .work_snapshot(h.project, h.task, 16)
        .await
        .unwrap();
    let pin = before.execution_input.unwrap();
    let outcome = h.runtime.dispatch_wake(dispatch_input(&h)).await.unwrap();
    assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { wake, .. } if wake == h.wake.id));
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    let received = h.provider.received.lock().unwrap().clone();
    assert_eq!(received.len(), 2);
    assert_eq!(received[1], h.input);
    assert_eq!(received[0].role(), Role::System);
    assert!(received[0].content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.contains("Never do any of these without asking the user first")
    )));
    let after = h
        .runtime
        .work_snapshot(h.project, h.task, 16)
        .await
        .unwrap();
    assert_eq!(after.execution_input, Some(pin));
    let startup = h.runtime.startup_snapshot(h.project, 100).await.unwrap();
    assert_eq!(startup.runs.len(), 1);
    assert_eq!(startup.runs[0].context.task, h.task);
    assert_eq!(startup.runs[0].context.owner.seat, h.target);
    let transcript = h
        .runtime
        .transcript_content_page(h.project, startup.runs[0].context.run, None, 8, 4096)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.role() == Role::Assistant
            && block.message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text } if text == "wake executor result")
            })
    }));
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}
