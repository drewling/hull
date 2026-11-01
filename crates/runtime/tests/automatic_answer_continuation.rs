use futures_util::stream;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AwayIntervalId, BlockedWorkContext, BlockedWorkItem,
    CommandId, ContentBlock, ContentHash, DecisionAnswer, DecisionHopState, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionResponsePayload, DecisionRevision, DecisionRouteHop,
    DecisionState, DecisionUrgency, Generation, Message, MessageId, PresenceMode, ProjectId,
    ProjectRelativePath, QueueItemId, Role, Scope, SeatId, SetPresenceInput, SourceRevision,
    TaskId, Timestamp, WakeId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    DecisionReadContext, ProviderRegistration, Runtime, RuntimeCommand, WakeDispatchInput,
    WakeDispatchOutcome, WorkExecutionInputV1,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput, Store,
};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const CONTINUATION_OUTPUT: &str = "continued after the automatic answer";

struct RunningCli(Option<std::process::Child>);

impl Drop for RunningCli {
    fn drop(&mut self) {
        let Some(child) = self.0.as_mut() else {
            return;
        };
        if child.try_wait().ok().flatten().is_none() {
            // The foreground CLI handles SIGINT by draining Runtime before exit.
            let _ = unsafe { libc::kill(child.id().cast_signed(), libc::SIGINT) };
            let _ = child.wait();
        }
    }
}

struct ContinuationProvider {
    calls: AtomicUsize,
    received: Arc<Mutex<Vec<Message>>>,
}

impl Provider for ContinuationProvider {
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
                Ok(ProviderEvent::TextDelta(CONTINUATION_OUTPUT.into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct Harness {
    _root: tempfile::TempDir,
    runtime: Runtime,
    store: Store,
    provider: Arc<ContinuationProvider>,
    route: RouteId,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    decision: DecisionId,
    option: DecisionOptionId,
    wake: WakeId,
    work_input: Message,
}

fn build_runtime(
    root: &Path,
    route: &RouteId,
    provider: &Arc<ContinuationProvider>,
) -> (Runtime, Store) {
    let provider_id = ProviderId::from("automatic-answer-continuation-provider");
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        root.join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "automatic-answer-continuation-model",
            None,
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Continuation test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    (runtime, store)
}

async fn seed_project_work(
    runtime: &Runtime,
    artifact_root: &Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    obligation: QueueItemId,
    prompt: &str,
) -> Message {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Automatic continuation".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Continue a blocked task".into(),
                outcome: "Resume after a routine choice".into(),
                done_condition: "The continuation run is recorded".into(),
                first_obligation: obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let work_input = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: prompt.into(),
        }],
    );
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![work_input.clone()],
    })
    .unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap(),
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
    };
    write_artifact(artifact_root, &artifact, &bytes);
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
    work_input
}

async fn create_routed_block(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    obligation: QueueItemId,
) -> (DecisionId, DecisionOptionId) {
    let owner_name = "automatic-answer-continuation-test".to_owned();
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            owner_name.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: obligation,
            expected_queue_version: 1,
            fence: owner.fence,
            reason: Some("Waiting for a routine decision".into()),
        })
        .await
        .unwrap();
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let created_at = Timestamp::now();
    let fixture = DecisionFixture {
        project,
        seat,
        task,
        obligation,
        generation: owner.fence.generation,
        decision,
        option,
        created_at,
    };
    let request = decision_request(&fixture);
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            fence: owner.fence,
            request,
        }))
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::AdvanceDecisionRoute(
            AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(seat),
                fence: Some(owner.fence),
                user_override_reason: None,
            },
        ))
        .await
        .unwrap();
    runtime
        .release_owner(project, owner.fence, owner_name)
        .await
        .unwrap();
    (decision, option)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn optional_saved_oauth_luna_resumes_away_auto_answered_work() {
    use std::env;

    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        return;
    }
    let scratch = env::var_os("HULL_REAL_PROVIDER_SCRATCH_DIR")
        .expect("set HULL_REAL_PROVIDER_SCRATCH_DIR to an isolated scratch parent");
    let auth_dir = env::var_os("HULL_REAL_PROVIDER_AUTH_DIR")
        .expect("set HULL_REAL_PROVIDER_AUTH_DIR to Hull's saved OAuth metadata directory");
    let scratch = Path::new(&scratch);
    let scratch = fs::canonicalize(scratch).expect("scratch parent exists");
    let allowed_scratch =
        fs::canonicalize(Path::new(&env::var("HOME").unwrap()).join(".jcode/scratch"))
            .expect("approved scratch root exists");
    assert!(scratch.starts_with(allowed_scratch));
    let root = tempfile::Builder::new()
        .prefix("slice07-auto-answer-")
        .tempdir_in(&scratch)
        .unwrap();
    let data_dir = root.path().join("hull-data");
    fs::create_dir_all(&data_dir).unwrap();
    for name in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(Path::new(&auth_dir).join(name), data_dir.join(name)).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            data_dir.join("provider-auth.json"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }

    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    let route = RouteId::from("slice07-fixture-route");
    let provider = Arc::new(ContinuationProvider {
        calls: AtomicUsize::new(0),
        received: Arc::new(Mutex::new(Vec::new())),
    });
    let (runtime, store) = build_runtime(&data_dir, &route, &provider);
    seed_project_work(
        &runtime,
        &data_dir.join("artifacts"),
        project,
        seat,
        task,
        obligation,
        "hi",
    )
    .await;
    let (decision, option) = create_routed_block(&runtime, project, seat, task, obligation).await;
    enable_away(&runtime).await;
    let wake = WakeId::new();
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: CommandId::new(),
                actor: Actor::System,
                origin: AnswerOrigin::Automatic {
                    delegating_authority: Actor::User,
                },
                selected_option: option,
                payload: DecisionResponsePayload::ResolveBlock {
                    answer: "Continue the reversible task".into(),
                },
                proposal: None,
                model_proposal: None,
                note: Some("Routine and reversible".into()),
            },
            fence: None,
            continuation_wake: Some(wake),
        }))
        .await
        .unwrap();
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 8)
            .await
            .unwrap()
            .len(),
        1,
        "automatic answer queues the continuation before the signed CLI starts"
    );
    runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(store);
    fs::rename(data_dir.join("store.sqlite"), data_dir.join("hull.sqlite")).unwrap();
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string()).unwrap();
    let route_id = env::var("HULL_REAL_PROVIDER_ROUTE").unwrap_or_else(|_| "luna".into());
    let mut routes: serde_json::Value =
        serde_json::from_slice(&fs::read(data_dir.join("provider-routes.json")).unwrap()).unwrap();
    let route = routes["routes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|route| route["id"] == route_id)
        .expect("saved OAuth metadata includes the selected proof route");
    let max_output_tokens = env::var("HULL_REAL_PROVIDER_MAX_OUTPUT_TOKENS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(32);
    route["max_output_tokens"] = serde_json::json!(max_output_tokens);
    match env::var("HULL_REAL_PROVIDER_EFFORT").as_deref() {
        Ok("unset") => {
            if let Some(fields) = route.as_object_mut() {
                fields.remove("effort");
            }
        }
        Ok(effort) => route["effort"] = serde_json::json!(effort),
        Err(_) => route["effort"] = serde_json::json!("low"),
    }
    routes["default_route"] = serde_json::json!(route_id);
    fs::write(
        data_dir.join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();

    let cli = env::var_os("HULL_SIGNED_HULL_CLI")
        .expect("set HULL_SIGNED_HULL_CLI to the signed Hull executable");
    let mut child = RunningCli(Some(
        Command::new(cli)
            .args(["--json", "run"])
            .env("HULL_DATA_DIR", &data_dir)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the signed Hull CLI child"),
    ));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let mut interrupted_at_deadline = false;
    let status = loop {
        if let Some(status) = child.0.as_mut().unwrap().try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            interrupted_at_deadline = true;
            assert_eq!(
                unsafe { libc::kill(child.0.as_mut().unwrap().id().cast_signed(), libc::SIGINT) },
                0
            );
            break child.0.as_mut().unwrap().wait().unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    };
    let output = child.0.take().unwrap().wait_with_output().unwrap();
    let stderr_path = scratch.join(format!(
        "real-provider-stderr-{}-{}.log",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    #[cfg(unix)]
    let mut stderr_file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stderr_path)
            .expect("create private child stderr log in scratch")
    };
    #[cfg(not(unix))]
    let mut stderr_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stderr_path)
        .expect("create child stderr log in scratch");
    stderr_file
        .write_all(&output.stderr)
        .expect("persist signed CLI child stderr");
    assert!(
        status.success(),
        "signed Hull CLI exited unsuccessfully ({status}); stderr saved at {}",
        stderr_path.display()
    );
    assert!(
        !output.stdout.is_empty(),
        "signed Hull CLI returned no run result"
    );
    let observer = Runtime::new(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let snapshot = observer.startup_snapshot(project, 16).await.unwrap();
    let run = snapshot
        .runs
        .iter()
        .find(|record| record.context.task == task)
        .expect("saved run for the continued task")
        .context
        .run;
    let mut cursor = None;
    let mut blocks = Vec::new();
    for _ in 0..16 {
        let transcript = observer
            .transcript_content_page(project, run, cursor, 8, 65_536)
            .await
            .unwrap();
        cursor = transcript.next_cursor;
        blocks.extend(transcript.blocks);
        if cursor.is_none() {
            break;
        }
    }
    let rendered = serde_json::to_string(&blocks).unwrap_or_default();
    assert!(
        rendered.contains("hull_hook.UserPromptSubmitComplete: accepted"),
        "signed CLI transcript omitted the UserPromptSubmit hook marker"
    );
    let response = blocks.iter().rev().find_map(|block| {
        (block.message.role() == Role::Assistant)
            .then(|| {
                block
                    .message
                    .content()
                    .iter()
                    .find_map(|content| match content {
                        ContentBlock::Text { text } if !text.trim().is_empty() => {
                            Some(text.clone())
                        }
                        _ => None,
                    })
            })
            .flatten()
    });
    let response = response.unwrap_or_default();
    assert!(
        !response.trim().is_empty(),
        "signed CLI recorded no continuation answer within the 90-second proof window (interrupted_at_deadline={interrupted_at_deadline})"
    );
    observer
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
    println!("Slice 07 saved-OAuth {route_id} response: {response}");
}

struct DecisionFixture {
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    obligation: QueueItemId,
    generation: Generation,
    decision: DecisionId,
    option: DecisionOptionId,
    created_at: Timestamp,
}

fn decision_request(fixture: &DecisionFixture) -> DecisionRequest {
    let project = fixture.project;
    let seat = fixture.seat;
    let task = fixture.task;
    let obligation = fixture.obligation;
    let generation = fixture.generation;
    let decision = fixture.decision;
    let option = fixture.option;
    let created_at = fixture.created_at;
    let scope = Scope::new(project, None, None).unwrap();
    DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope,
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(obligation),
            requester: seat,
            requester_generation: generation,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: created_at,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: created_at,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            count: 1,
            items: vec![BlockedWorkItem {
                task: Some(task),
                obligation: Some(obligation),
                scope,
                summary: "One routine work item is blocked".into(),
            }],
            summary: "One blocked work item".into(),
        },
        question_kind: DecisionQuestionKind::ResolveBlock,
        question: "Which routine option should the seat use?".into(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::ResolveBlock,
            label: "Continue with the reversible option".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

async fn enable_away(runtime: &Runtime) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
}

async fn harness() -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    let route = RouteId::from("automatic-answer-continuation-route");
    let provider = Arc::new(ContinuationProvider {
        calls: AtomicUsize::new(0),
        received: Arc::new(Mutex::new(Vec::new())),
    });
    let (runtime, store) = build_runtime(root.path(), &route, &provider);
    let work_input = seed_project_work(
        &runtime,
        &root.path().join("artifacts"),
        project,
        seat,
        task,
        obligation,
        "Continue the routine task after its decision is answered",
    )
    .await;
    let (decision, option) = create_routed_block(&runtime, project, seat, task, obligation).await;
    enable_away(&runtime).await;
    Harness {
        _root: root,
        runtime,
        store,
        provider,
        route,
        project,
        seat,
        task,
        decision,
        option,
        wake: WakeId::new(),
        work_input,
    }
}

fn automatic_answer(h: &Harness) -> AnswerDecisionInput {
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: h.decision,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor: Actor::System,
            origin: AnswerOrigin::Automatic {
                delegating_authority: Actor::User,
            },
            selected_option: h.option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Use the reversible option and continue".into(),
            },
            proposal: None,
            model_proposal: None,
            note: Some("Routine work, reversible action, no external side effect".into()),
        },
        fence: None,
        continuation_wake: Some(h.wake),
    }
}

async fn assert_dispatched_continuation(h: &Harness) {
    let pending = h
        .runtime
        .pending_wakes_due(h.project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, h.wake);
    assert_eq!(pending[0].task, h.task);
    assert_eq!(pending[0].target, h.seat);
    assert_eq!(
        h.store
            .work_snapshot(h.project, h.task, 8)
            .unwrap()
            .obligations[0]
            .blocked_reason,
        None
    );
    let outcome = h
        .runtime
        .dispatch_wake(WakeDispatchInput {
            project: h.project,
            wake: pending[0].clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: format!("automatic-answer-wake:{}", h.wake),
            now: Timestamp::now(),
            expires_at: Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(30)),
            route: Some(h.route.clone()),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/automatic-answer-test.toml").unwrap(),
                ContentHash::sha256(b"automatic-answer test route"),
            )),
            effort: Some(hull_providers::ProviderEffort::Low),
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake, .. } if wake == h.wake
    ));
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        h.provider.received.lock().unwrap().last(),
        Some(&h.work_input)
    );
    let startup = h.runtime.startup_snapshot(h.project, 16).await.unwrap();
    let run = startup
        .runs
        .iter()
        .find(|run| run.context.task == h.task)
        .expect("automatic answer wake starts the blocked task again")
        .context
        .run;
    let transcript = h
        .runtime
        .transcript_content_page(h.project, run, None, 8, 4096)
        .await
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.role() == Role::Assistant
            && block.message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text } if text == CONTINUATION_OUTPUT)
            })
    }));
    assert_eq!(
        h.runtime
            .pending_wakes_due(h.project, Timestamp::now(), 8)
            .await
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn automatic_resolve_block_answer_commits_and_dispatches_one_continuation() {
    let h = Box::pin(harness()).await;
    let answer = automatic_answer(&h);
    let receipt = h
        .runtime
        .submit(RuntimeCommand::AnswerDecision(answer.clone()))
        .await
        .unwrap();
    assert_eq!(
        h.runtime
            .submit(RuntimeCommand::AnswerDecision(answer))
            .await
            .unwrap(),
        receipt,
        "exact replay returns the original automatic-answer receipt"
    );

    let history = h
        .runtime
        .decision_history_page(
            &DecisionReadContext::for_local_user(vec![h.project]).unwrap(),
            h.project,
            h.decision,
            None,
            8,
        )
        .await
        .unwrap();
    assert!(history.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::DecisionAnswered { answer, .. }
            if matches!(
                answer.origin,
                AnswerOrigin::Automatic {
                    delegating_authority: Actor::User
                }
            ) && answer.actor == Actor::System
    )));
    assert_dispatched_continuation(&h).await;
    h.runtime
        .shutdown(hull_runtime::ShutdownMode::Drain)
        .await
        .unwrap();
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
