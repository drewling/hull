use super::*;
use hull_store::PortableDefinitionEntity;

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
enum PortableSourceMutation {
    MissingReference,
    ChangedRevision,
}

#[allow(clippy::too_many_lines)] // One durable fixture covers both mutations.
async fn recovery_rejects_portable_source_mutation(mutation: PortableSourceMutation) {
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
            )?;
            store.start_attempt_with_dispatch_tracking(
                CommandId::new(),
                run,
                attempt,
                route,
                admission.context.owner,
            )?;
            Ok(admission.context.owner)
        })
        .await
        .unwrap();

    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Interrupted,
                fence,
            )?;
            store.transition_run(CommandId::new(), run, RunState::Interrupted, fence)?;
            store.release_owner(project, fence, &holder)
        })
        .await
        .unwrap();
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

    let result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run,
            attempt: AttemptId::new(),
            messages: Vec::new(),
            max_output_tokens: Some(32),
        })
        .await;
    assert!(
        matches!(result, Err(RuntimeError::ContextSourceUnavailable)),
        "recovery accepted a {mutation:?} source: {result:?}"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn interrupted_retry_rejects_missing_portable_instruction_reference_before_dispatch() {
    recovery_rejects_portable_source_mutation(PortableSourceMutation::MissingReference).await;
}

#[tokio::test]
async fn interrupted_retry_rejects_changed_portable_instruction_pin_before_dispatch() {
    recovery_rejects_portable_source_mutation(PortableSourceMutation::ChangedRevision).await;
}
