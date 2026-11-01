use super::*;
use futures_util::stream;

struct PortableInstructionUpdateProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    saw_update_result: Arc<AtomicBool>,
    update_outcome: Arc<Mutex<Option<ToolOutcome>>>,
}

impl Provider for PortableInstructionUpdateProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let saw_read_result = self.saw_read_result.clone();
        let saw_update_result = self.saw_update_result.clone();
        let update_outcome = self.update_outcome.clone();
        Box::pin(async move {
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
                saw_update_result.store(
                    outcomes.iter().any(|outcome| match outcome {
                        ToolOutcome::Success { content } => content.iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text.contains("updated lead seat instructions"))
                        }),
                        _ => false,
                    }),
                    Ordering::SeqCst,
                );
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
    assert_eq!(
        fs::read_to_string(project_root.join("roles/lead.md")).unwrap(),
        "updated lead instructions"
    );
    assert_eq!(
        runtime
            .latest_project_undo_file_count(project, seat)
            .await
            .unwrap(),
        None
    );
}
