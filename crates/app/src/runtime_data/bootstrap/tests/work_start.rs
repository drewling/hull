use super::*;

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
fn missing_route_credentials_reject_start_before_creating_a_seat() {
    let mut fixture = ComposerStartFixture::new();
    fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;

    let result = fixture.executor.block_on(
        fixture
            .data
            .start_work_with_progress(fixture.plan("Say only: Started reply"), None),
    );
    assert!(matches!(
        result,
        Err(error) if error == "Connect OpenAI to start work."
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
fn completed_new_work_closes_only_its_project_obligation() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let other_project = ProjectId::new();
        let other_owner = SeatId::new();
        let other_task = TaskId::new();
        fixture
            .runtime
            .create_project(other_project, "Other project".into(), std::env::temp_dir())
            .await
            .unwrap();
        fixture
            .runtime
            .create_seat(
                other_project,
                other_owner,
                "Other owner".into(),
                "implementer".into(),
            )
            .await
            .unwrap();
        fixture
            .runtime
            .create_work(CreateWorkInput {
                task: other_task,
                scope: Scope::new(other_project, None, None).unwrap(),
                title: "Unrelated task".into(),
                outcome: "Remain pending".into(),
                done_condition: "Not run".into(),
                owner: other_owner,
            })
            .await
            .unwrap();

        let mut admitted_events = hull_runtime::testing::run_starts(&fixture.runtime);
        let plan = fixture.plan("Create todo.txt");
        let task = plan.create.task;
        let expected_run = plan.run;
        let expected_owner = plan.create.owner;
        let mut started = fixture
            .data
            .start_work_with_progress(plan, None)
            .await
            .unwrap();
        assert!(started.provisional.is_per_run());
        let admitted = tokio::time::timeout(Duration::from_secs(5), admitted_events.recv())
            .await
            .expect("the run change is published")
            .expect("the change stream remains open");
        assert_eq!(admitted.project, Some(fixture.project));
        assert_eq!(started.task, Some(task));
        assert_eq!(admitted.run, expected_run);
        assert_eq!(admitted.owner, expected_owner);
        assert_eq!(started.run, admitted.run);
        assert_eq!(started.attempt, hull_core::AttemptId::FIRST);
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider run starts");
        fixture.provider_release.notify_one();
        started.completion.await.unwrap().unwrap();
        let super::super::RunProvisionalEvent::Delta(output) =
            started.provisional.recv().await.unwrap()
        else {
            panic!("expected direct run output");
        };
        assert_eq!(output.run, started.run);
        assert_eq!(output.text, "Started reply");

        let completed = fixture
            .runtime
            .work_snapshot(fixture.project, task, 10)
            .await
            .unwrap();
        assert_eq!(completed.state, hull_core::TaskState::Completed);
        assert_active_work_task(&fixture.runtime, fixture.project, task, None).await;

        let unchanged = fixture
            .runtime
            .work_snapshot(other_project, other_task, 10)
            .await
            .unwrap();
        assert_eq!(unchanged.state, hull_core::TaskState::Pending);
        assert_active_work_task(&fixture.runtime, other_project, other_task, Some(1)).await;

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn admitted_work_keeps_its_receipt_when_change_notifications_lag() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let mut lagging = hull_runtime::testing::run_starts(&fixture.runtime);
        let seed = fixture.plan("Start the seat");
        fixture
            .runtime
            .ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
                project: fixture.project,
                candidate_seat: seed.create.owner,
                explicitly_selected_seat: None,
            })
            .await
            .expect("the project seat is ready");
        for _ in 0..129 {
            let mut plan = fixture.plan("Complete this request");
            plan.create.task = TaskId::new();
            plan.run = RunId::new();
            generate_prepared_work(&fixture, plan).await;
        }
        assert!(matches!(
            lagging.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
        ));
        let mut plan = fixture.plan("Complete after lag");
        plan.create.task = TaskId::new();
        plan.run = RunId::new();
        generate_prepared_work(&fixture, plan).await;

        let mut plan = fixture.plan("Finish after lag");
        plan.create.task = TaskId::new();
        plan.run = RunId::new();
        let expected_task = plan.create.task;
        let expected_run = plan.run;
        let expected_owner = plan.create.owner;
        let started = fixture
            .data
            .start_work_with_progress(plan, None)
            .await
            .expect("per-intent admission is independent of the lagged subscriber");
        assert_eq!(started.project, Some(fixture.project));
        assert_eq!(started.task, Some(expected_task));
        assert_eq!(started.run, expected_run);
        assert_eq!(started.owner, expected_owner);
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the final run reaches the provider");
        fixture.provider_release.notify_one();
        started
            .completion
            .await
            .expect("the final run completion is observed")
            .expect("the final run completes");
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

async fn generate_prepared_work(
    fixture: &ComposerStartFixture,
    plan: super::super::WorkStartPlan,
) -> hull_runtime::RunAdmitted {
    fixture
        .runtime
        .create_work(plan.create.clone())
        .await
        .expect("the persisted task is ready for generation");
    let run = plan.run;
    let work = (plan.create.scope, plan.create.task);
    let owner = plan.create.owner;
    let delivery = fixture
        .runtime
        .generate_prepared_work_with_stream(run, work, owner, vec![plan.authored_message])
        .expect("the prepared work delivery is registered");
    let hull_runtime::PreparedWorkDelivery {
        admitted: admission,
        completion,
        handle: _handle,
    } = delivery;
    let admitted = tokio::time::timeout(Duration::from_secs(5), admission)
        .await
        .expect("the request-specific receipt arrives")
        .expect("the admission sender remains alive");
    assert_eq!(admitted.project, Some(fixture.project));
    assert_eq!(admitted.task, Some(work.1));
    assert_eq!(admitted.run, run);
    assert_eq!(admitted.owner, owner);
    tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
        .await
        .expect("the admitted run reaches the provider");
    fixture.provider_release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), completion)
        .await
        .expect("the run completion arrives")
        .expect("the completion sender remains alive")
        .expect("the admitted run completes");
    admitted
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
            Some(Ok(pending)) if pending.count == expected_count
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
            .start_work_with_progress(fixture.plan("Say only: Started reply"), None)
            .await
            .expect("work starts before reads are saturated");
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider run is active before Stop");

        let guards: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match fixture.data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                _ => panic!("foreground read slot should be available"),
            })
            .collect();
        let cancellation = fixture.data.cancel_run(started.run).await;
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
        assert_eq!(
            fixture.provider.request_count(),
            1,
            "Stop must not replay the run"
        );
        fixture
            .runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("fixture Runtime shuts down cleanly");
    });
}

#[test]
fn dispatch_without_admission_receipt_reports_prestart_failure() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let mut plan = fixture.plan("Say only: Started reply");
        let seat = fixture
            .runtime
            .ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
                project: fixture.project,
                candidate_seat: plan.create.owner,
                explicitly_selected_seat: None,
            })
            .await
            .unwrap();
        plan.create.owner = seat;
        fixture
            .runtime
            .create_work_with_message(plan.create.clone(), plan.authored_message.clone())
            .await
            .unwrap();
        // Request a different task so the spawned generation fails before durable admission.
        plan.create.task = hull_core::TaskId::new();
        let guard = fixture.data.tracker.begin_operation().unwrap();
        let result = fixture
            .data
            .dispatch_start_run(fixture.runtime.clone(), plan, guard)
            .await;
        let Err(error) = result else {
            panic!("an unadmitted work run must not be reported as started");
        };
        assert_eq!(
            error,
            "The work was saved, but the provider run did not start. Retry the same work."
        );
        assert_eq!(fixture.provider.request_count(), 0);
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn drain_waits_for_an_admitted_idle_seat_run() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let started = fixture
            .data
            .start_work_with_progress(fixture.plan("Say only: Started reply"), None)
            .await
            .expect("the run is admitted");
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider is active before drain");
        let runtime = fixture.runtime.clone();
        let mut drain = tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut drain)
                .await
                .is_err(),
            "Drain must wait for accepted generation to finish"
        );
        fixture.provider_release.notify_one();
        started
            .completion
            .await
            .expect("the accepted run completion is observed")
            .expect("Drain does not cancel accepted work");
        drain.await.expect("the drain task joins").unwrap();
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
            .start_work_with_progress(fixture.plan("Say only: Started reply"), None),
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
        .expect("the active project is available in the New Work picker")
        .projects;
    assert!(
        projects
            .iter()
            .any(|project| { project.id == fixture.project && project.archived_at.is_none() })
    );
    fixture
        .executor
        .block_on(fixture.runtime.archive_project(fixture.project, true))
        .expect("project can be archived after New Work selected it");

    let Err(error) = fixture.executor.block_on(
        fixture
            .data
            .start_work_with_progress(fixture.plan("Say only: Started reply"), None),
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
