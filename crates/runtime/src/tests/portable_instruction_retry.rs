use super::*;
use hull_store::{PortableDefinitionEntity, PrepareLeadSeatInstructionWrite};

#[tokio::test]
async fn runtime_added_seat_in_imported_project_can_generate_without_portable_source() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let other = SeatId::new();
    std::fs::write(project_root.join("roles/lead.md"), "lead instructions").unwrap();
    std::fs::write(project_root.join("roles/other.md"), "other instructions").unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable recovery"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"roles/lead.md"}},{{"id":"{other}","name":"Other","role":"worker","instructions":"roles/other.md"}}]}}"#
        ),
    )
    .unwrap();

    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();
    std::fs::remove_file(project_root.join("roles/other.md")).unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Added worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Run added worker".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "hi",
            Some(16),
        ))
        .await;

    assert!(result.is_ok(), "added seat generation failed: {result:?}");
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn changed_manifest_cannot_hide_a_missing_imported_seat_reference() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let replacement = SeatId::new();
    std::fs::write(project_root.join("roles/lead.md"), "lead instructions").unwrap();
    let manifest_path = project_root.join(".hull/project.json");
    std::fs::write(
        &manifest_path,
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable recovery"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
        ),
    )
    .unwrap();

    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    runtime
        .import_project_folder(project_root.clone())
        .await
        .unwrap()
        .unwrap();

    let database = Connection::open(root.path().join("store.sqlite")).unwrap();
    database
        .execute(
            "DELETE FROM portable_definition_sources WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            params![project.to_string(), lead.to_string()],
        )
        .unwrap();
    drop(database);
    std::fs::write(
        manifest_path,
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable recovery"}},"project_lead_seat_id":"{replacement}","seats":[{{"id":"{replacement}","name":"Replacement","role":"worker","instructions":"roles/replacement.md"}}]}}"#
        ),
    )
    .unwrap();

    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Added worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Run added worker".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "hi",
            Some(16),
        ))
        .await;

    assert!(matches!(
        result,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[derive(Clone, Copy, Debug)]
enum RecoveryBoundary {
    BlockedResume,
    InterruptedRetry,
}

#[derive(Clone, Copy, Debug)]
enum PortableSourceMutation {
    MissingReference,
    ChangedRevision,
}

#[allow(clippy::too_many_lines)] // One durable fixture covers both recovery boundaries and mutations.
async fn recovery_rejects_portable_source_mutation(
    boundary: RecoveryBoundary,
    mutation: PortableSourceMutation,
) {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let instruction_path = ProjectRelativePath::new("roles/lead.md").unwrap();
    std::fs::write(
        project_root.join(instruction_path.as_str()),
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

    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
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
            title: "Recover portable run".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let original_source = runtime
        .store_call(move |store| store.portable_project_definition_sources(project))
        .await
        .unwrap()
        .unwrap()
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(seat))
        .unwrap()
        .source;
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let wake_source = SourceRevision::new(
        ProjectRelativePath::new("requests/start.md").unwrap(),
        ContentHash::sha256(b"wake input"),
    );
    let run = RunId::new();
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let holder = format!("hull-runtime:{run}");
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let operation_for_seed = operation_ref.clone();
    let holder_for_seed = holder.clone();
    let source_for_seed = original_source.clone();
    let route_for_seed = route_source.clone();
    let wake_for_seed = wake_source.clone();
    let fence = runtime
        .store_call(move |store| {
            let admission = store.admit_generate(
                CommandId::new(),
                &GeneratePayloadHashV1(ContentHash::sha256(b"seed portable recovery")),
                run,
                attempt,
                task,
                &scope,
                vec![route_for_seed, source_for_seed, wake_for_seed],
                seat,
                &holder_for_seed,
                expiry,
                &operation_for_seed,
            )?;
            store.start_attempt_with_dispatch_tracking(
                CommandId::new(),
                run,
                attempt,
                route,
                admission.context.owner,
                &operation_for_seed,
            )?;
            Ok(admission.context.owner)
        })
        .await
        .unwrap();

    match boundary {
        RecoveryBoundary::InterruptedRetry => {
            let operation_for_interrupt = operation_ref.clone();
            runtime
                .store_call(move |store| {
                    store.transition_attempt(
                        CommandId::new(),
                        run,
                        attempt,
                        AttemptState::Interrupted,
                        fence,
                        &operation_for_interrupt,
                    )?;
                    store.transition_run(
                        CommandId::new(),
                        run,
                        RunState::Interrupted,
                        fence,
                        &operation_for_interrupt,
                    )?;
                    store.release_owner(fence, &holder, &operation_for_interrupt)
                })
                .await
                .unwrap();
        }
        RecoveryBoundary::BlockedResume => {
            let (transcript_records, transcript_snapshot) = runtime
                .store_call(move |store| store.context_transcripts_with_snapshot(run))
                .await
                .unwrap();
            let input = hull_store::BlockInterruptedRunInput {
                command_id: CommandId::new(),
                run,
                attempt,
                fence,
                transcript_records,
                transcript_snapshot,
            };
            let operation_for_block = operation_ref.clone();
            runtime
                .store_call(move |store| store.block_interrupted_run(&input, &operation_for_block))
                .await
                .unwrap();
            operation.bind_generation(run, attempt).unwrap();
            operation.complete_generation(&runtime).await.unwrap();
            runtime.release_owner(project, fence, holder).await.unwrap();
        }
    }
    drop(operation);
    drop(operation_ref);
    runtime.reconcile_startup(project, 100).await.unwrap();

    let database = Connection::open(root.path().join("store.sqlite")).unwrap();
    match mutation {
        PortableSourceMutation::MissingReference => {
            database
                .execute(
                    "DELETE FROM portable_definition_sources WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
                    params![project.to_string(), seat.to_string()],
                )
                .unwrap();
        }
        PortableSourceMutation::ChangedRevision => {
            let updated = b"changed lead instructions";
            let changed_hash = ContentHash::sha256(updated);
            std::fs::write(project_root.join(instruction_path.as_str()), updated).unwrap();
            database
                .execute(
                    "UPDATE portable_definition_sources SET content_hash=?3 WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
                    params![project.to_string(), seat.to_string(), changed_hash.to_string()],
                )
                .unwrap();
        }
    }
    drop(database);

    let result = match boundary {
        RecoveryBoundary::InterruptedRetry => {
            runtime
                .submit(RuntimeCommand::RetryInterrupted {
                    command_id: CommandId::new(),
                    project,
                    run,
                    attempt: AttemptId::new(),
                    messages: Vec::new(),
                    max_output_tokens: Some(32),
                })
                .await
        }
        RecoveryBoundary::BlockedResume => {
            runtime
                .resume_blocked_run(
                    CommandId::new(),
                    project,
                    run,
                    AttemptId::new(),
                    Vec::new(),
                    Some(32),
                    None,
                )
                .await
        }
    };
    assert!(
        matches!(result, Err(RuntimeError::ContextSourceUnavailable)),
        "recovery accepted a {mutation:?} source at {boundary:?}: {result:?}"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn interrupted_retry_rejects_missing_portable_instruction_reference_before_dispatch() {
    recovery_rejects_portable_source_mutation(
        RecoveryBoundary::InterruptedRetry,
        PortableSourceMutation::MissingReference,
    )
    .await;
}

#[tokio::test]
async fn blocked_resume_rejects_changed_portable_instruction_pin_before_dispatch() {
    recovery_rejects_portable_source_mutation(
        RecoveryBoundary::BlockedResume,
        PortableSourceMutation::ChangedRevision,
    )
    .await;
}

#[tokio::test]
async fn blocked_resume_rejects_missing_portable_instruction_reference_before_dispatch() {
    recovery_rejects_portable_source_mutation(
        RecoveryBoundary::BlockedResume,
        PortableSourceMutation::MissingReference,
    )
    .await;
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "The regression crosses imported workspace revision metadata, interrupted run pins, staged source settlement, and retry provider dispatch."
)]
async fn retry_rejects_changed_portable_instruction_pin_before_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let instruction_path = ProjectRelativePath::new("roles/lead.md").unwrap();
    let original_text = "original lead instructions";
    std::fs::write(project_root.join(instruction_path.as_str()), original_text).unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable retry"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
        ),
    )
    .unwrap();

    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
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
            title: "Interrupted portable run".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let portable_source = runtime
        .store_call(move |store| store.portable_project_definition_sources(project))
        .await
        .unwrap()
        .unwrap()
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(seat))
        .unwrap();
    let original_source = portable_source.source.clone();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let unrelated_source = SourceRevision::new(
        ProjectRelativePath::new("requests/start.md").unwrap(),
        ContentHash::sha256(b"wake input"),
    );
    let run = RunId::new();
    let original_attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let holder = format!("hull-runtime:{run}");
    let original_operation = runtime.begin_project_operation(project).await.unwrap();
    let original_operation_ref = original_operation.reference();
    let source_for_admission = original_source.clone();
    let route_for_admission = route_source.clone();
    let unrelated_for_admission = unrelated_source.clone();
    let holder_for_admission = holder.clone();
    runtime
        .store_call(move |store| {
            let admission = store.admit_generate(
                CommandId::new(),
                &GeneratePayloadHashV1(ContentHash::sha256(b"seed interrupted portable run")),
                run,
                original_attempt,
                task,
                &scope,
                vec![
                    route_for_admission,
                    source_for_admission,
                    unrelated_for_admission,
                ],
                seat,
                &holder_for_admission,
                expiry,
                &original_operation_ref,
            )?;
            store.start_attempt(
                CommandId::new(),
                run,
                original_attempt,
                route_snapshot,
                admission.context.owner,
                &original_operation_ref,
            )?;
            store.transition_attempt(
                CommandId::new(),
                run,
                original_attempt,
                AttemptState::Interrupted,
                admission.context.owner,
                &original_operation_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                run,
                RunState::Interrupted,
                admission.context.owner,
                &original_operation_ref,
            )?;
            store.release_owner(
                admission.context.owner,
                &holder_for_admission,
                &original_operation_ref,
            )?;
            Ok(admission.context.owner)
        })
        .await
        .unwrap();
    drop(original_operation);
    runtime.reconcile_startup(project, 100).await.unwrap();

    let update_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: update_task,
            title: "Update lead instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let update_run = RunId::new();
    let update_attempt = AttemptId::new();
    let update_holder = format!("hull-runtime:{update_run}");
    let update_operation = runtime.begin_project_operation(project).await.unwrap();
    let update_operation_ref = update_operation.reference();
    let update_admission_operation_ref = update_operation_ref.clone();
    let update_scope = Scope::new(project, None, None).unwrap();
    let update_route = route_source.clone();
    let update_holder_for_admission = update_holder.clone();
    let update_admission = runtime
        .store_call(move |store| {
            let admission = store.admit_generate(
                CommandId::new(),
                &GeneratePayloadHashV1(ContentHash::sha256(b"seed lead instruction update run")),
                update_run,
                update_attempt,
                update_task,
                &update_scope,
                vec![update_route.clone()],
                seat,
                &update_holder_for_admission,
                expiry,
                &update_admission_operation_ref,
            )?;
            store.start_attempt(
                CommandId::new(),
                update_run,
                update_attempt,
                AttemptRouteSnapshot {
                    provider: "scripted".into(),
                    route: "scripted-route".into(),
                    model: "test-model".into(),
                    source_revision: update_route,
                    credential_ref: None,
                },
                admission.context.owner,
                &update_admission_operation_ref,
            )?;
            Ok(admission)
        })
        .await
        .unwrap();
    let updated_bytes = b"new lead instructions".to_vec();
    let update_fence = update_admission.context.owner;
    let write = runtime
        .store_call({
            let root = project_root.clone();
            let expected_source = portable_source.clone();
            let operation = update_operation_ref.clone();
            move |store| {
                store.prepare_lead_seat_instruction_write(
                    PrepareLeadSeatInstructionWrite {
                        command_id: CommandId::new(),
                        project,
                        run: update_run,
                        project_root: root,
                        expected_source: expected_source,
                        bytes: updated_bytes,
                        fence: update_fence,
                        tool_round: None,
                    },
                    &operation,
                )
            }
        })
        .await
        .unwrap();
    let install_root = project_root.clone();
    let install_operation = update_operation_ref.clone();
    let update_fence = update_admission.context.owner;
    let installed = runtime
        .store_call(move |store| {
            store.install_staged_write(
                install_root,
                write.command_id,
                update_fence,
                &install_operation,
            )
        })
        .await
        .unwrap();
    assert_eq!(installed.status, hull_core::FileWriteStatus::Installed);
    assert_eq!(installed.path, instruction_path);

    let update_operation_for_finish = update_operation_ref.clone();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                update_run,
                update_attempt,
                AttemptState::Completed,
                update_fence,
                &update_operation_for_finish,
            )?;
            store.transition_run(
                CommandId::new(),
                update_run,
                RunState::Completed,
                update_fence,
                &update_operation_for_finish,
            )?;
            store.release_owner(update_fence, &update_holder, &update_operation_for_finish)
        })
        .await
        .unwrap();
    drop(update_operation);

    let persisted_snapshot = runtime
        .store_call(move |store| store.generation_retry_snapshot(project, run, original_attempt))
        .await
        .unwrap();
    let pinned_sources = &persisted_snapshot.run.unwrap().context.sources;
    assert!(pinned_sources.contains(&original_source));
    assert!(pinned_sources.contains(&route_source));
    assert!(pinned_sources.contains(&unrelated_source));
    let retry = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run,
            attempt: AttemptId::new(),
            messages: Vec::new(),
            max_output_tokens: Some(32),
        })
        .await;
    assert!(matches!(retry, Err(RuntimeError::ContextSourceUnavailable)));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
