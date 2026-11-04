use super::*;
use futures_util::stream;
use hull_store::{
    PortableDefinitionEntity, PrepareLeadSeatInstructionWrite, ProjectMutationRound,
    ProjectMutationSnapshotState,
};

struct PortableInstructionUpdateProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    saw_update_result: Arc<AtomicBool>,
    update_outcome: Arc<Mutex<Option<ToolOutcome>>>,
    source_change_before_update: Option<std::path::PathBuf>,
    retry_after_conflict: bool,
    retry_outcomes: Arc<Mutex<Vec<ToolOutcome>>>,
}

impl Provider for PortableInstructionUpdateProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    #[allow(
        clippy::too_many_lines,
        reason = "This fake provider orchestrates the public tool-call lifecycle for updater regressions."
    )]
    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let saw_read_result = self.saw_read_result.clone();
        let saw_update_result = self.saw_update_result.clone();
        let update_outcome = self.update_outcome.clone();
        let source_change_before_update = self.source_change_before_update.clone();
        let retry_after_conflict = self.retry_after_conflict;
        let retry_outcomes = self.retry_outcomes.clone();
        Box::pin(async move {
            if invocation == 1
                && let Some(path) = source_change_before_update
            {
                std::fs::write(path, "newer external instructions")
                    .map_err(|_| ProviderError::Transient)?;
            }
            if invocation == 1 {
                saw_read_result.store(
                    request.messages().iter().flat_map(Message::content).any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Success { content }
                                if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text == "original lead instructions"))))
                    }),
                    Ordering::SeqCst,
                );
            }
            if invocation >= 2 {
                let outcomes: Vec<_> = request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                        _ => None,
                    })
                    .collect();
                *update_outcome.lock().unwrap() = outcomes.last().cloned();
                if let Some(outcome) = outcomes.last() {
                    retry_outcomes.lock().unwrap().push(outcome.clone());
                }
                saw_update_result.store(
                    outcomes.iter().any(|outcome| match outcome {
                        ToolOutcome::Success { content } => content.iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text.contains("updated lead seat instructions"))
                        }),
                        _ => false,
                    }),
                    Ordering::SeqCst,
                );
                if invocation == 2 && retry_after_conflict {
                    let name = "project.update_lead_seat_instructions";
                    let arguments = serde_json::json!({
                        "instructions": "updated lead instructions"
                    });
                    let provider_call_id = ProviderCallId::new("portable-instructions-retry")
                        .map_err(|_| ProviderError::Transient)?;
                    let fragment =
                        serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
                    return Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::ToolCallStarted {
                            index: 0,
                            provider_call_id: provider_call_id.clone(),
                            name: name.into(),
                        }),
                        Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                        Ok(ProviderEvent::ToolCallComplete {
                            index: 0,
                            provider_call_id,
                            name: name.into(),
                            arguments,
                        }),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream);
                }
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("updated".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }

            let (name, arguments) = if invocation == 0 {
                (
                    "project.read_file",
                    serde_json::json!({"path":"roles/lead.md"}),
                )
            } else {
                (
                    "project.update_lead_seat_instructions",
                    serde_json::json!({"instructions":"updated lead instructions"}),
                )
            };
            let provider_call_id =
                ProviderCallId::new(format!("portable-instructions-{invocation}"))
                    .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: name.into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path test checks lead authorization, read-receipt CAS, staged source settlement, and undo invalidation together."
)]
async fn lead_can_update_existing_portable_instructions_after_reading_them() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    fs::create_dir_all(project_root.join(".hull")).unwrap();
    fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    fs::write(
        project_root.join("roles/lead.md"),
        "original lead instructions",
    )
    .unwrap();
    fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable update"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
        ),
    )
    .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_update_result = Arc::new(AtomicBool::new(false));
    let update_outcome = Arc::new(Mutex::new(None));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(PortableInstructionUpdateProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            saw_update_result: saw_update_result.clone(),
            update_outcome: update_outcome.clone(),
            source_change_before_update: None,
            retry_after_conflict: false,
            retry_outcomes: Arc::new(Mutex::new(Vec::new())),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_update_lead_seat_instructions(project, project_root.clone()),
        ],
    );
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Update lead instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let run = RunId::new();
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Update the lead instructions",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(
        saw_update_result.load(Ordering::SeqCst),
        "latest tool result: {:?}",
        update_outcome.lock().unwrap()
    );
    assert!(matches!(
        update_outcome.lock().unwrap().as_ref(),
        Some(ToolOutcome::Success { content })
            if content.iter().any(|block| matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("undo is unavailable for this tool round")
            ))
    ));
    assert_eq!(
        fs::read_to_string(project_root.join("roles/lead.md")).unwrap(),
        "updated lead instructions"
    );
    let undo_rounds = runtime
        .store_call(move |store| store.project_mutation_rounds_for_undo(project, seat))
        .await
        .unwrap();
    assert!(
        undo_rounds.iter().all(|round| round.run != run),
        "the installed portable update must not remain available for undo"
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path test checks stale-source conflict handling and read-receipt pinning across a retry."
)]
async fn stale_instruction_update_retry_requires_a_fresh_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let instruction_path = project_root.join("roles/lead.md");
    std::fs::write(&instruction_path, "original lead instructions").unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable update"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
        ),
    )
    .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let retry_outcomes = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(PortableInstructionUpdateProvider {
            calls: calls.clone(),
            saw_read_result: Arc::new(AtomicBool::new(false)),
            saw_update_result: Arc::new(AtomicBool::new(false)),
            update_outcome: Arc::new(Mutex::new(None)),
            source_change_before_update: Some(instruction_path.clone()),
            retry_after_conflict: true,
            retry_outcomes: retry_outcomes.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_update_lead_seat_instructions(project, project_root.clone()),
        ],
    );
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Update lead instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Update the lead instructions",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let outcomes = retry_outcomes.lock().unwrap();
    assert!(matches!(
        outcomes.first(),
        Some(ToolOutcome::Error { code, .. }) if code == "source_revision_changed"
    ));
    assert!(matches!(
        outcomes.get(1),
        Some(ToolOutcome::Error { code, .. }) if code == "read_required"
    ));
    assert_eq!(
        std::fs::read_to_string(instruction_path).unwrap(),
        "newer external instructions"
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One recovery fixture proves pending snapshot persistence, staged-write reconciliation, and undo-unavailable cleanup together."
)]
async fn startup_recovers_pending_portable_instruction_snapshot_and_write() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let run = RunId::new();
    let task = TaskId::new();
    let path = ProjectRelativePath::new("roles/lead.md").unwrap();
    std::fs::write(
        project_root.join(path.as_str()),
        "original lead instructions",
    )
    .unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable recovery"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
        ),
    )
    .unwrap();

    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(PortableInstructionUpdateProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            saw_read_result: Arc::new(AtomicBool::new(false)),
            saw_update_result: Arc::new(AtomicBool::new(false)),
            update_outcome: Arc::new(Mutex::new(None)),
            source_change_before_update: None,
            retry_after_conflict: false,
            retry_outcomes: Arc::new(Mutex::new(Vec::new())),
        }),
        vec![
            ToolRegistration::project_file_write(project, project_root.clone()),
            ToolRegistration::project_update_lead_seat_instructions(project, project_root.clone()),
        ],
    );
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();
    let expected = runtime
        .store_call(move |store| {
            Ok(store
                .portable_project_definition_sources(project)?
                .unwrap()
                .references
                .into_iter()
                .find(|reference| reference.entity == PortableDefinitionEntity::Seat(seat))
                .unwrap())
        })
        .await
        .unwrap();
    let run_source = expected.source.clone();
    let holder = "portable-recovery-test";
    let owner = runtime
        .store_call(move |store| {
            store.create_task(
                CommandId::new(),
                project,
                task,
                "Recover portable instructions",
                QueueItemId::new(),
                seat,
            )?;
            let owner = store
                .acquire_owner(
                    project,
                    seat,
                    holder,
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                )?
                .fence;
            store.begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    owner,
                    vec![run_source],
                ),
            )?;
            Ok(owner)
        })
        .await
        .unwrap();
    let capture_root = project_root.clone();
    let capture_path = path.clone();
    runtime
        .store_call(move |store| {
            store.capture_project_mutation_before(
                capture_root,
                project,
                run,
                seat,
                1,
                &capture_path,
                owner,
            )
        })
        .await
        .unwrap();
    let command_id = CommandId::new();
    let stage_root = project_root.clone();
    runtime
        .store_call(move |store| {
            store.prepare_lead_seat_instruction_write(PrepareLeadSeatInstructionWrite {
                command_id,
                project,
                run,
                project_root: stage_root,
                expected_source: expected,
                bytes: b"recovered lead instructions".to_vec(),
                fence: owner,
                tool_round: Some(1),
            })
        })
        .await
        .unwrap();
    let mutation_round = ProjectMutationRound {
        project,
        seat,
        run,
        tool_round: 1,
        root_identity: project_root
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    };
    let pending_round = mutation_round.clone();
    let pending = runtime
        .store_call(move |store| store.project_mutation_snapshots_for_undo(&pending_round))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, ProjectMutationSnapshotState::Pending);

    runtime
        .store_call(move |store| store.release_owner_during_recovery(project, owner, holder))
        .await
        .unwrap();
    runtime.reconcile_startup(project, 100).await.unwrap();

    assert_eq!(
        std::fs::read_to_string(project_root.join(path.as_str())).unwrap(),
        "recovered lead instructions"
    );
    let installed = runtime
        .store_call(move |store| store.project_mutation_snapshots_for_undo(&mutation_round))
        .await
        .unwrap();
    assert_eq!(
        installed,
        Vec::new(),
        "the updater's undo-unavailable snapshot is discarded when recovery installs the write"
    );
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(snapshot.staged_writes, Vec::new());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
