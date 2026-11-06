use super::*;
use futures_util::stream;

struct PortableInstructionUpdateProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    saw_write_result: Arc<AtomicBool>,
    saw_update_result: Arc<AtomicBool>,
    update_outcome: Arc<Mutex<Option<ToolOutcome>>>,
    source_change_before_update: Option<std::path::PathBuf>,
    retry_after_conflict: bool,
    write_before_update: bool,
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
        let saw_write_result = self.saw_write_result.clone();
        let saw_update_result = self.saw_update_result.clone();
        let update_outcome = self.update_outcome.clone();
        let source_change_before_update = self.source_change_before_update.clone();
        let retry_after_conflict = self.retry_after_conflict;
        let write_before_update = self.write_before_update;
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
                saw_write_result.store(
                    outcomes.iter().any(|outcome| match outcome {
                        ToolOutcome::Success { content } => content.iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text.contains("installed roles/lead.md"))
                        }),
                        _ => false,
                    }),
                    Ordering::SeqCst,
                );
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

            if invocation == 1 && write_before_update {
                let calls = [
                    (
                        "project.write_file",
                        serde_json::json!({
                            "path": "roles/lead.md",
                            "content": "original lead instructions",
                            "expected_hash": hull_core::ContentHash::sha256(b"original lead instructions").as_str()
                        }),
                    ),
                    (
                        "project.update_lead_seat_instructions",
                        serde_json::json!({"instructions":"updated lead instructions"}),
                    ),
                ];
                let mut events = Vec::with_capacity(calls.len() * 3 + 1);
                for (index, (name, arguments)) in calls.into_iter().enumerate() {
                    let index = u32::try_from(index).map_err(|_| ProviderError::Transient)?;
                    let provider_call_id =
                        ProviderCallId::new(format!("portable-instructions-{invocation}-{index}"))
                            .map_err(|_| ProviderError::Transient)?;
                    let fragment =
                        serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
                    events.push(Ok(ProviderEvent::ToolCallStarted {
                        index,
                        provider_call_id: provider_call_id.clone(),
                        name: name.into(),
                    }));
                    events.push(Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index,
                        fragment,
                    }));
                    events.push(Ok(ProviderEvent::ToolCallComplete {
                        index,
                        provider_call_id,
                        name: name.into(),
                        arguments,
                    }));
                }
                events.push(Ok(ProviderEvent::Completed));
                return Ok(Box::pin(stream::iter(events)) as ProviderStream);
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
    reason = "This public-path test checks lead authorization, read-receipt CAS, and undo invalidation for portable source updates together."
)]
async fn lead_can_update_portable_instructions_after_same_round_file_write() {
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
    let saw_write_result = Arc::new(AtomicBool::new(false));
    let saw_update_result = Arc::new(AtomicBool::new(false));
    let update_outcome = Arc::new(Mutex::new(None));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(PortableInstructionUpdateProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            saw_write_result: saw_write_result.clone(),
            saw_update_result: saw_update_result.clone(),
            update_outcome: update_outcome.clone(),
            source_change_before_update: None,
            retry_after_conflict: false,
            write_before_update: true,
            retry_outcomes: Arc::new(Mutex::new(Vec::new())),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_file_write(project, project_root.clone()),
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
    assert!(saw_write_result.load(Ordering::SeqCst));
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
            saw_write_result: Arc::new(AtomicBool::new(false)),
            saw_update_result: Arc::new(AtomicBool::new(false)),
            update_outcome: Arc::new(Mutex::new(None)),
            source_change_before_update: Some(instruction_path.clone()),
            retry_after_conflict: true,
            write_before_update: false,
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
