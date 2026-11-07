use super::*;

#[test]
fn default_route_presentation_reports_missing_auth_metadata() {
    let mut fixture = ComposerStartFixture::new();
    let presentation = fixture.data.default_route_presentation();
    assert!(presentation.disabled_reason.is_none());

    fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;
    let presentation = fixture.data.default_route_presentation();
    assert_eq!(
        presentation.disabled_reason.as_deref(),
        Some("Sign in to OpenAI to start work.")
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn project_load_error_keeps_runtime_cause_without_exposing_it_in_ui_copy() {
    use std::error::Error;

    let error = ProjectLoadError::from(hull_runtime::RuntimeError::ShuttingDown);

    assert_eq!(error.to_string(), "project data operation failed");
    assert!(matches!(
        error
            .source()
            .and_then(|source| source.downcast_ref::<hull_runtime::RuntimeError>()),
        Some(hull_runtime::RuntimeError::ShuttingDown)
    ));
}

#[test]
fn project_load_error_keeps_executor_join_failure_as_source() {
    use std::error::Error;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let join_error = runtime.block_on(async {
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        task.await.unwrap_err()
    });
    let error = ProjectLoadError::TaskFailed(Arc::new(join_error));

    assert_eq!(error.to_string(), "project data task failed");
    assert!(
        error
            .source()
            .and_then(|source| source.downcast_ref::<tokio::task::JoinError>())
            .is_some()
    );
}

#[test]
fn missing_route_credentials_reject_start_before_creating_a_seat() {
    let mut fixture = ComposerStartFixture::new();
    fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;

    let result = fixture.executor.block_on(
        fixture
            .data
            .start_work(fixture.plan("Say only: Started reply")),
    );
    assert!(matches!(
        result,
        Err(error) if error.to_string() == "Sign in to OpenAI to start work."
    ));

    let snapshot = fixture
        .executor
        .block_on(fixture.runtime.seat_view_snapshot(fixture.project, 10))
        .unwrap();
    assert_eq!(snapshot.seats, Vec::default());

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn paused_new_work_returns_queued_without_dispatching_provider() {
    let fixture = ComposerStartFixture::new();
    fixture
        .executor
        .block_on(fixture.runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: fixture.project,
            seat: fixture.owner,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
        .unwrap();
    fixture
        .store
        .set_seat_delivery_policy(
            CommandId::new(),
            fixture.project,
            fixture.owner,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();

    let authored = "Do not dispatch while paused";
    let plan = fixture.plan(authored);
    let task = plan.create.task;
    let outcome = fixture
        .executor
        .block_on(fixture.data.start_work_with_outcome(plan, None));

    assert!(matches!(
        outcome,
        Ok(super::super::WorkStartOutcome::Queued { project, owner })
            if project == fixture.project && owner == fixture.owner
    ));
    assert!(fixture.requested.lock().unwrap().is_none());

    let snapshot = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .project_active_work_snapshot(fixture.project),
        )
        .unwrap();
    let saved_work = snapshot
        .items
        .iter()
        .find(|item| item.task == task)
        .expect("queued New Work remains visible in Project Home Active Work");
    assert!(matches!(
        &saved_work.pending_obligations,
        ViewAvailability::Available(pending)
            if pending.count == 1 && pending.owner_seat_ids == vec![fixture.owner]
    ));

    let input = fixture
        .executor
        .block_on(fixture.runtime.task_execution_input(fixture.project, task))
        .unwrap();
    assert_eq!(
        input.messages[0].content(),
        &[ContentBlock::Text {
            text: authored.to_owned(),
        }]
    );
    assert!(
        fixture
            .executor
            .block_on(fixture.runtime.latest_run_for_task(fixture.project, task))
            .unwrap()
            .is_none()
    );

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn completed_new_work_closes_only_its_project_obligation() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let other_project = ProjectId::new();
        let other_owner = SeatId::new();
        let other_task = TaskId::new();
        let other_item = hull_core::QueueItemId::new();
        fixture
            .runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: other_project,
                name: "Other project".into(),
                root: None,
            })
            .await
            .unwrap();
        fixture
            .runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: other_project,
                seat: other_owner,
                name: "Other owner".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap();
        fixture
            .runtime
            .submit(RuntimeCommand::CreateWork {
                input: CreateWorkInput {
                    command_id: CommandId::new(),
                    task: other_task,
                    scope: Scope::new(other_project, None, None).unwrap(),
                    title: "Unrelated task".into(),
                    outcome: "Remain pending".into(),
                    done_condition: "Not run".into(),
                    first_obligation: other_item,
                    owner: other_owner,
                    source_revision: None,
                },
            })
            .await
            .unwrap();

        let plan = fixture.plan("Create todo.txt");
        let task = plan.create.task;
        let item = plan.create.first_obligation;
        let started = match fixture
            .data
            .start_work_with_outcome(plan, None)
            .await
            .unwrap()
        {
            super::super::super::WorkStartOutcome::Started(started) => started,
            super::super::super::WorkStartOutcome::Queued { .. } => panic!("work should start"),
        };
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider run starts");
        fixture.provider_release.notify_one();
        started.completion.await.unwrap().unwrap();

        let completed = fixture
            .runtime
            .work_snapshot(fixture.project, task, 10)
            .await
            .unwrap();
        assert!(completed.obligations.iter().any(|obligation| {
            obligation.id == item && obligation.state == hull_runtime::QueueItemState::Completed
        }));
        assert_active_work_task(&fixture.runtime, fixture.project, task, None).await;

        let unchanged = fixture
            .runtime
            .work_snapshot(other_project, other_task, 10)
            .await
            .unwrap();
        assert!(unchanged.obligations.iter().any(|obligation| {
            obligation.id == other_item && obligation.state == hull_runtime::QueueItemState::Pending
        }));
        assert_active_work_task(&fixture.runtime, other_project, other_task, Some(1)).await;

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

async fn assert_active_work_task(
    runtime: &hull_runtime::Runtime,
    project: ProjectId,
    task: TaskId,
    expected_pending_count: Option<usize>,
) {
    let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();
    let item = snapshot
        .items
        .iter()
        .find(|candidate| candidate.task == task);
    if let Some(expected_count) = expected_pending_count {
        assert!(matches!(
            item.map(|candidate| &candidate.pending_obligations),
            Some(ViewAvailability::Available(pending)) if pending.count == expected_count
        ));
    } else {
        assert!(item.is_none());
    }
}

#[test]
fn cancel_run_is_not_blocked_by_full_foreground_read_admission() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let started = fixture
            .data
            .start_work_with_outcome(fixture.plan("Say only: Started reply"), None)
            .await
            .expect("work starts before reads are saturated");
        let super::super::super::WorkStartOutcome::Started(started) = started else {
            panic!("the fixture should start the provider run");
        };
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider run is active before Stop");

        let guards: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match fixture.data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("foreground read slot should be available"),
            })
            .collect();
        let cancellation = fixture.data.cancel_run(CommandId::new(), started.run).await;
        drop(guards);

        assert!(
            cancellation.is_ok(),
            "Stop must reach Runtime even when read admission is full: {cancellation:?}"
        );
        let completion = tokio::time::timeout(Duration::from_secs(5), started.completion)
            .await
            .expect("cancelled run should complete")
            .expect("cancelled run completion should be observed");
        assert!(
            completion.is_err(),
            "cancellation should end the provider run"
        );
        fixture
            .runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("fixture Runtime shuts down cleanly");
    });
}

#[test]
fn new_work_start_shows_safe_message_after_runtime_shutdown() {
    let fixture = ComposerStartFixture::new();
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .expect("fixture Runtime shuts down before the start attempt");

    let Err(error) = fixture.executor.block_on(
        fixture
            .data
            .start_work(fixture.plan("Say only: Started reply")),
    ) else {
        panic!("a stopped Runtime cannot start New Work");
    };

    assert_eq!(
        error.to_string(),
        "A seat could not be prepared for this work. Retry the same request."
    );
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn archive_after_project_selection_shows_unarchive_recovery_instead_of_retry() {
    let fixture = ComposerStartFixture::new();
    let projects = fixture
        .executor
        .block_on(fixture.data.load_projects(0, 10))
        .result
        .expect("the active project is available in the New Work picker")
        .projects;
    assert!(
        projects
            .iter()
            .any(|project| { project.id == fixture.project && project.archived_at.is_none() })
    );
    fixture
        .executor
        .block_on(fixture.runtime.submit(RuntimeCommand::ArchiveProject {
            command_id: CommandId::new(),
            project: fixture.project,
            archived: true,
        }))
        .expect("project can be archived after New Work selected it");

    let Err(error) = fixture.executor.block_on(
        fixture
            .data
            .start_work(fixture.plan("Say only: Started reply")),
    ) else {
        panic!("archived projects must reject new work");
    };

    assert_eq!(
        error.to_string(),
        "This project is archived. Unarchive it before starting work."
    );

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .expect("fixture Runtime shuts down cleanly");
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}
