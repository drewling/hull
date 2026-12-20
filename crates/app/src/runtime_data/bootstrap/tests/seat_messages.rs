use super::*;

#[test]
fn malformed_arguments_and_invalid_template_do_not_reach_the_provider() {
    let fixture = ComposerStartFixture::new();
    let command_path = fixture.root.join(".agents/commands/review.md");
    std::fs::create_dir_all(command_path.parent().unwrap()).unwrap();
    std::fs::write(&command_path, "Review $1").unwrap();

    let result = fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                fixture.project,
                fixture.owner,
                "Reviewer".into(),
                "worker".into(),
            )
            .await
            .unwrap();
        let seat = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == fixture.owner)
            .expect("the command test seat is available");

        fixture
            .data
            .send_seat_message(
                seat,
                "  /review 'unclosed".into(),
                hull_core::RunId::new(),
                Vec::new(),
                false,
            )
            .await
    });

    assert!(matches!(
        result,
        Err(error)
            if error == "Command arguments could not be read. Check the quoting and required arguments."
    ));
    std::fs::write(&command_path, "Review $999999999999999999999999999999").unwrap();
    let overflow = fixture.executor.block_on(async {
        let seat = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == fixture.owner)
            .unwrap();
        fixture
            .data
            .send_seat_message(
                seat,
                "/review file".into(),
                hull_core::RunId::new(),
                Vec::new(),
                false,
            )
            .await
    });
    assert!(
        matches!(overflow, Err(error) if error == "The command could not be loaded. Check its file and any referenced project files, then try again.")
    );
    assert_eq!(fixture.provider.request_count(), 0);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn shutdown_cancels_an_admitted_active_seat_message_without_reporting_success() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let initial = fixture
            .data
            .start_work_with_progress(fixture.plan("Create a task for the follow-up"), None)
            .await
            .expect("the initial work starts");
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the initial work reaches the provider");

        let seat = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .expect("the running task seat loads")
            .seats
            .into_iter()
            .find(|seat| seat.seat == initial.owner)
            .expect("the running task seat remains available");
        assert!(
            matches!(&seat.current_task, Ok(Some(_))),
            "the App call must use the existing active-task path"
        );
        let run = RunId::new();
        let data = fixture.data.clone();
        let send = tokio::spawn(async move {
            data.send_seat_message(
                seat,
                "Continue the same task".into(),
                run,
                Vec::new(),
                false,
            )
            .await
        });
        let tracker = fixture.data.host_data().tracker;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let registered = hull_runtime::testing::has_cancellable_operations(&tracker);
                if registered {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the active-task send registers its shutdown token");
        let super::super::super::SeatMessageResult::Queued(queued) =
            tokio::time::timeout(Duration::from_secs(5), send)
                .await
                .expect("the busy seat reports the follow-up as queued")
                .expect("the App send task remains observable")
                .expect("the follow-up is accepted")
        else {
            panic!("the request waits for the occupied seat instead of starting a new task");
        };

        fixture.provider_release.notify_one();
        initial
            .completion
            .await
            .expect("the initial completion is observed")
            .expect("the initial work completes");
        let started = tokio::time::timeout(Duration::from_secs(5), queued.admission)
            .await
            .expect("the active-task follow-up is admitted")
            .expect("the follow-up is accepted")
            .expect("a queued follow-up starts its own run");
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the follow-up reaches the provider");
        assert_eq!(fixture.provider.request_count(), 2);

        tokio::time::timeout(Duration::from_secs(10), tracker.close_and_drain())
            .await
            .expect("shutdown drains the cancellation-aware App operation");
        let completion = tokio::time::timeout(Duration::from_secs(10), started.completion)
            .await
            .expect("the cancelled run completion arrives")
            .expect("the cancelled run completion remains observable");
        assert!(
            completion.is_err(),
            "cancellation is not a successful completion"
        );
        assert_eq!(
            fixture
                .runtime
                .run_record(Some(fixture.project), run)
                .await
                .expect("the run record is readable")
                .expect("the follow-up run was admitted")
                .state,
            RunState::Cancelled
        );
        assert_eq!(
            fixture.provider.request_count(),
            2,
            "the request is not replayed"
        );
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn compaction_refuses_unavailable_seat_model_even_when_host_has_a_default() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                fixture.project,
                fixture.owner,
                "Reviewer".into(),
                "worker".into(),
            )
            .await
            .unwrap();
        let selected = hull_core::SeatModelRoute::new("composer-start-proof-route").unwrap();
        fixture
            .runtime
            .request_seat_model_change(fixture.project, fixture.owner, selected)
            .await
            .unwrap();
        let mut settings = fixture
            .runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap();
        let mut replacement = settings.route_summaries[0].clone();
        replacement.id = hull_runtime::RouteId::from("different-default");
        settings.default_route = Some(replacement.id.clone());
        settings.configured_routes = vec![replacement.id.clone()];
        settings.route_summaries[0].enabled = false;
        settings.route_summaries.push(replacement);
        fixture
            .runtime
            .set_initial_host_provider_route_settings(settings)
            .unwrap();
        let seat = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == fixture.owner)
            .unwrap();
        let error = fixture
            .data
            .compact_seat_context(
                seat,
                hull_runtime::commands::CompactCommand { what_to_keep: None },
            )
            .await
            .unwrap_err();
        assert_eq!(
            error,
            "The selected model is unavailable. Check provider settings."
        );
        assert_eq!(fixture.provider.request_count(), 0);
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}
