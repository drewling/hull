use super::*;

#[test]
fn admitted_work_keeps_its_receipt_when_change_notifications_lag() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let mut lagging = hull_runtime::testing::run_starts(&fixture.runtime);
        let seed = fixture.plan("Start the seat");
        // The project's lead is the first idle seat, so it owns the work, not the candidate.
        let owner = fixture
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
            plan.create.owner = owner;
            plan.run = RunId::new();
            generate_prepared_work(&fixture, plan).await;
        }
        assert!(matches!(
            lagging.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
        ));
        let mut plan = fixture.plan("Complete after lag");
        plan.create.task = TaskId::new();
        plan.create.owner = owner;
        plan.run = RunId::new();
        generate_prepared_work(&fixture, plan).await;

        let mut plan = fixture.plan("Finish after lag");
        plan.create.task = TaskId::new();
        plan.run = RunId::new();
        let expected_task = plan.create.task;
        let expected_run = plan.run;
        let expected_owner = owner;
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
        .generate_prepared_work_with_stream(run, work, owner, plan.create.input)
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

#[test]
fn shutdown_can_cancel_an_admitted_work_turn() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let started = fixture
            .data
            .start_work_with_progress(fixture.plan("Keep working"), None)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            fixture.data.tracker.close_and_drain().await;
            fixture
                .runtime
                .shutdown(ShutdownMode::CancelActive)
                .await
                .unwrap();
        })
        .await
        .expect("shutdown must not wait for the active answer before cancelling it");
        assert!(started.completion.await.unwrap().is_err());
    });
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
