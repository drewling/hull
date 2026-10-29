use futures_util::stream;
use hull_core::{
    Actor, ArtifactRef, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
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
    root: tempfile::TempDir,
    runtime: Runtime,
    project: ProjectId,
    task: TaskId,
    target: SeatId,
    first_seat: SeatId,
    source: QueueItemId,
    successor: QueueItemId,
    route: RouteId,
    provider: Arc<WakeProvider>,
    wake: hull_store::WakeIntent,
    input: Message,
    evidence: Option<ArtifactRef>,
}

#[allow(clippy::too_many_lines)]
async fn harness(with_input: bool, with_evidence: bool) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let first_seat = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let route = RouteId::from("wake-test-route");
    let provider = Arc::new(WakeProvider {
        calls: AtomicUsize::new(0),
        received: Arc::new(Mutex::new(Vec::new())),
    });
    let runtime = runtime_for(root.path(), route.clone(), provider.clone());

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
    let successor = QueueItemId::new();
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

    let evidence = with_evidence.then(|| {
        let bytes = b"handoff evidence";
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/handoff/evidence.txt")).unwrap(),
            content_hash: ContentHash::sha256(bytes),
            media_type: Some("text/plain".into()),
        };
        write_artifact(&root.path().join("artifacts"), &artifact, bytes);
        artifact
    });
    let holder = "wake-test-first-owner".to_owned();
    let first_owner = runtime
        .acquire_owner(
            project,
            first_seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    if let Some(artifact) = evidence.clone() {
        let revision = runtime
            .work_snapshot(project, task, 32)
            .await
            .unwrap()
            .revision;
        runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project,
                task,
                item: obligation,
                expected_work_revision: revision,
                fence: first_owner.fence,
                artifact,
            })
            .await
            .unwrap();
    }
    runtime
        .submit(RuntimeCommand::HandoffWork {
            command_id: CommandId::new(),
            task,
            source: obligation,
            successor,
            from_owner: first_seat,
            to_owner: target,
            fence: first_owner.fence,
            context: hull_core::WorkHandoffContext {
                summary: "Continue the current work.".into(),
                next_action: "Review the existing task and proceed.".into(),
                evidence: evidence.clone().into_iter().collect(),
            },
        })
        .await
        .unwrap();
    runtime
        .release_owner(project, first_owner.fence, holder)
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
        root,
        runtime,
        project,
        task,
        target,
        first_seat,
        source: obligation,
        successor,
        route,
        provider,
        wake,
        input,
        evidence,
    }
}

fn runtime_for(root: &Path, route: RouteId, provider: Arc<WakeProvider>) -> Runtime {
    Runtime::new(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![Route::new(
            route,
            ProviderId::from("wake-test-provider"),
            "https://example.invalid",
            "wake-test-model",
            None,
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("wake-test-provider"),
            name: "Wake test provider".into(),
            adapter: provider,
        }],
    )
    .unwrap()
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
        route: Some(h.route.clone()),
        route_source: Some(SourceRevision::new(
            ProjectRelativePath::new("routes/wake-test.toml").unwrap(),
            ContentHash::sha256(b"wake route"),
        )),
        effort: Some(hull_providers::ProviderEffort::Low),
        max_output_tokens: Some(32),
    }
}

#[tokio::test]
async fn missing_execution_input_is_unavailable_before_wake_claim() {
    let h = harness(false, false).await;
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
        .release_owner(h.project, claim.lease.fence, input.holder)
        .await
        .unwrap();
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn wake_dispatch_uses_authored_input_and_claimed_owner_fence() {
    let h = harness(true, false).await;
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
    assert_eq!(received.len(), 5);
    assert_eq!(received[0].role(), Role::System);
    assert!(received[0].content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.contains("Avoid irreversible harm outside the project")
    )));
    assert_eq!(received[1].role(), Role::System);
    assert!(received[1].content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.starts_with("Date: ") && text.contains("\nOS: ") && text.contains("\nCWD: ")
    )));
    assert_eq!(received[2].role(), Role::System);
    assert!(received[2].content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.contains("Trusted handoff framing")
                && text.contains("untrusted contextual data")
                && text.contains("higher-priority instructions")
                && !text.contains("Continue the current work.")
                && !text.contains("Review the existing task and proceed.")
    )));
    assert_eq!(received[3], h.input);
    assert_eq!(received[4].role(), Role::User);
    assert!(received[4].content().iter().any(|block| matches!(
        block,
        ContentBlock::Text { text }
            if text.starts_with(&format!("Predecessor handoff data from seat {} to seat {} for task {}", h.first_seat, h.target, h.task))
                && text.contains(&format!("Source obligation: {}", h.source))
                && text.contains(&format!("Successor obligation: {}", h.successor))
                && text.contains("Summary of predecessor outcome:")
                && text.contains("Continue the current work.")
                && text.contains("Suggested next action:")
                && text.contains("Review the existing task and proceed.")
                && text.contains("Selected evidence reference pointers:")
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

#[tokio::test]
async fn unavailable_handoff_evidence_leaves_wake_pending_for_retry() {
    let mut h = harness(true, true).await;
    let artifact = h.evidence.as_ref().unwrap();
    let path = h.root.path().join("artifacts").join(artifact.path.as_str());
    fs::remove_file(&path).unwrap();

    let outcome = h.runtime.dispatch_wake(dispatch_input(&h)).await.unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Unavailable {
            wake,
            reason: WakeUnavailableReason::HandoffEvidenceUnavailable,
        } if wake == h.wake.id
    ));
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        h.runtime
            .pending_wakes_due(h.project, Timestamp::from_utc(chrono::Utc::now()), 8)
            .await
            .unwrap()
            .iter()
            .filter(|wake| wake.id == h.wake.id)
            .count(),
        1
    );

    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(h.runtime);
    h.runtime = runtime_for(h.root.path(), h.route.clone(), h.provider.clone());
    h.runtime.reconcile_startup(h.project, 100).await.unwrap();

    write_artifact(
        &h.root.path().join("artifacts"),
        artifact,
        b"handoff evidence",
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        h.runtime
            .pending_wakes_due(h.project, Timestamp::from_utc(chrono::Utc::now()), 8)
            .await
            .unwrap()
            .iter()
            .filter(|wake| wake.id == h.wake.id)
            .count(),
        1
    );
    let retried = h.runtime.dispatch_wake(dispatch_input(&h)).await.unwrap();
    assert!(matches!(
        retried,
        WakeDispatchOutcome::Dispatched { wake, .. } if wake == h.wake.id
    ));
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    let received = h.provider.received.lock().unwrap().clone();
    assert!(received.contains(&h.input));
    assert!(received.iter().any(|message| {
        message.role() == Role::User
            && message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text }
                    if text.starts_with("Predecessor handoff data from seat ")
                        && text.contains("Summary of predecessor outcome:")
                        && text.contains("Continue the current work.")
                        && text.contains("Suggested next action:")
                        && text.contains("Review the existing task and proceed.")
                        && text.contains("Selected evidence reference pointers:"))
            })
    }));
}
