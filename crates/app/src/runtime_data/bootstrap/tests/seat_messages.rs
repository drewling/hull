use super::*;

#[test]
fn unconfirmed_host_submission_has_safe_copy_and_does_not_claim_admission() {
    let fixture = ComposerStartFixture::new();
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let result = fixture
        .executor
        .block_on(fixture.data.host_data().send_seat_message(
            crate::seat_view::SeatViewTarget {
                project: None,
                seat: fixture.data.hull_seat_id(),
            },
            None,
            "saved draft".to_owned(),
            hull_core::RunId::new(),
            None,
        ));
    assert!(
        matches!(result, Err(error) if error == "Couldn't confirm the message. Check the transcript before sending again.")
    );
}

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
                None,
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
            .send_seat_message(seat, "/review file".into(), hull_core::RunId::new(), None)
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
fn app_accepts_followup_and_compacts_completed_new_work() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let authored_context = "Earlier grocery planning details. ".repeat(1_000);
        let started = fixture
            .data
            .start_work_with_progress(fixture.plan(&authored_context), None)
            .await
            .expect("New Work starts through the app facade");
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the New Work provider run starts");
        fixture.provider_release.notify_one();
        started
            .completion
            .await
            .expect("the provider completion is observed")
            .expect("New Work completes");

        let mut snapshot = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .expect("the completed seat view loads");
        let seat = snapshot
            .seats
            .drain(..)
            .find(|seat| seat.seat == fixture.owner)
            .expect("New Work created the seat");

        let followup = fixture
            .data
            .send_seat_message(
                seat,
                "Add a banana to the grocery list".into(),
                hull_core::RunId::new(),
                None,
            )
            .await
            .expect("an ordinary follow-up can start on the idle seat");
        let super::super::super::SeatMessageResult::Started(followup) = followup else {
            panic!("an ordinary follow-up on the completed task should start a run");
        };
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the follow-up reaches the provider");
        fixture.provider_release.notify_one();
        followup
            .completion
            .await
            .expect("the follow-up completion is observed")
            .expect("the follow-up completes");

        let mut snapshot = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .expect("the follow-up seat view loads");
        let seat = snapshot
            .seats
            .drain(..)
            .find(|seat| seat.seat == fixture.owner)
            .expect("the followed-up seat remains available");

        let send =
            fixture
                .data
                .send_seat_message(seat, "/compact".into(), hull_core::RunId::new(), None);
        tokio::pin!(send);
        let provider_started =
            tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified());
        tokio::pin!(provider_started);
        let result = tokio::select! {
            result = &mut send => result,
            started = &mut provider_started => {
                started.expect("app compaction reaches the provider after acquiring an idle owner");
                fixture.provider_release.notify_one();
                send.await
            }
        };
        match result {
            Ok(super::super::super::SeatMessageResult::Compacted) => {}
            Ok(_) => panic!("idle-seat /compact did not return the Compacted result"),
            Err(error) => panic!("idle-seat /compact failed: {error}"),
        }

        let after_compaction = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .expect("the seat view reloads after compaction");
        assert!(
            after_compaction
                .seats
                .iter()
                .any(|seat| seat.seat == fixture.owner),
            "the New Work seat remains available"
        );
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn compaction_failure_reports_the_actual_error() {
    let fixture = ComposerStartFixture::new();
    fixture
        .executor
        .block_on(fixture.runtime.create_seat(
            fixture.project,
            fixture.owner,
            "Compact test".into(),
            "worker".into(),
        ))
        .unwrap();

    let seat = fixture
        .executor
        .block_on(fixture.runtime.seat_view_snapshot(fixture.project, 10))
        .unwrap()
        .seats
        .into_iter()
        .next()
        .expect("the compact test seat is available");

    let result = fixture.executor.block_on(fixture.data.send_seat_message(
        seat,
        "/compact".into(),
        hull_core::RunId::new(),
        None,
    ));
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();

    match result {
        Err(error) => assert_eq!(error, "Compaction failed: run does not exist"),
        Ok(_) => panic!("/compact should reach the local compaction handler"),
    }
}

#[test]
fn routine_intent_starts_with_the_project_lead_and_keeps_target_as_preference() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let requested_seat = SeatId::new();
        fixture
            .runtime
            .create_seat(
                fixture.project,
                requested_seat,
                "Support triage".to_owned(),
                "worker".to_owned(),
            )
            .await
            .unwrap();
        let lead = fixture
            .runtime
            .ensure_default_project_lead(fixture.project)
            .await
            .unwrap()
            .designation
            .seat
            .expect("the project has a designated lead");
        assert_ne!(lead, requested_seat);
        let mismatch = fixture
            .data
            .send_routine_intent_to_lead(
                "Keep this draft".to_owned(),
                None,
                Some(requested_seat),
                hull_core::RunId::new(),
                None,
            )
            .await;
        assert!(matches!(mismatch, Err(error) if error.contains("lead changed")));
        assert_eq!(fixture.provider.request_count(), 0);

        let requested_run = hull_core::RunId::new();
        let (sent_to, result) = fixture
            .data
            .send_routine_intent_to_lead(
                "Review support tickets monthly".to_owned(),
                Some(requested_seat),
                Some(lead),
                requested_run,
                None,
            )
            .await
            .unwrap();
        assert_eq!(sent_to, lead);
        let super::super::super::SeatMessageResult::Started(started) = result else {
            panic!("new project lead work should start immediately");
        };
        assert_eq!(started.owner, lead);
        assert_eq!(started.run, requested_run);

        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fixture.provider_started.notified(),
        )
        .await
        .expect("the project lead receives the prompt");
        let observed = fixture.requested_text().unwrap();
        assert!(observed.contains("Routine intent"), "{observed}");
        assert!(
            observed.contains("Never guess missing or ambiguous schedule details"),
            "{observed}"
        );
        assert!(observed.contains("IANA time zone"), "{observed}");
        assert!(
            observed.contains("weekdays for weekly schedules"),
            "{observed}"
        );
        assert!(
            observed.contains("one-off, daily, and weekly schedules"),
            "{observed}"
        );
        assert!(observed.contains("persisted target"), "{observed}");
        assert!(
            observed.contains("Review support tickets monthly"),
            "{observed}"
        );
        assert!(
            observed.contains(&format!(
                "Support triage (stable seat ID: {requested_seat}) as a target preference"
            )),
            "{observed}"
        );
        assert!(
            observed.contains("You remain responsible for choosing the routine target"),
            "{observed}"
        );
        let auto_guidance = routine_target_guidance(None);
        assert!(auto_guidance.contains("project.list_seats"));
        assert!(auto_guidance.contains("If the result is truncated"));

        fixture.provider_release.notify_one();
        started.completion.await.unwrap().unwrap();
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "The App shutdown regression must observe the whole active-send cancellation outcome."
)]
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
            .find(|seat| seat.seat == fixture.owner)
            .expect("the running task seat remains available");
        assert!(
            matches!(&seat.current_task, Ok(Some(_))),
            "the App call must use the existing active-task path"
        );
        let run = RunId::new();
        let data = fixture.data.clone();
        let send = tokio::spawn(async move {
            data.send_seat_message(seat, "Continue the same task".into(), run, None)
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
        assert!(
            !send.is_finished(),
            "the request waits for the occupied seat instead of starting a new task"
        );

        fixture.provider_release.notify_one();
        initial
            .completion
            .await
            .expect("the initial completion is observed")
            .expect("the initial work completes");
        let result = tokio::time::timeout(Duration::from_secs(5), send)
            .await
            .expect("the active-task follow-up is admitted")
            .expect("the App send task remains observable")
            .expect("the follow-up is accepted");
        let super::super::super::SeatMessageResult::Started(started) = result else {
            panic!("the active-task follow-up should start a run");
        };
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
        assert_eq!(completion.unwrap(), RunState::Cancelled);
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
fn stopping_an_admitted_seat_message_reports_cancelled_not_provider_failure() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                fixture.project,
                fixture.owner,
                "Builder".to_owned(),
                "worker".to_owned(),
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
            .unwrap();
        let run = RunId::new();
        let result = fixture
            .data
            .send_seat_message(seat, "Stop this response".into(), run, None)
            .await
            .unwrap();
        let super::super::super::SeatMessageResult::Started(started) = result else {
            panic!("seat message must start");
        };
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("provider started");
        fixture.runtime.cancel(run).await.unwrap();
        let completion = tokio::time::timeout(Duration::from_secs(5), started.completion)
            .await
            .expect("completion arrives")
            .expect("completion remains observable");
        assert_eq!(completion.unwrap(), RunState::Cancelled);
        assert_eq!(
            fixture
                .runtime
                .run_record(Some(fixture.project), run)
                .await
                .unwrap()
                .unwrap()
                .state,
            RunState::Cancelled
        );
        assert_eq!(fixture.provider.request_count(), 1);
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn seat_message_run_id_matches_its_completed_runtime_event() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                fixture.project,
                fixture.owner,
                "Builder".to_owned(),
                "worker".to_owned(),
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
            .expect("the submitted seat is in the project snapshot");
        let submitted_run = RunId::new();
        let result = fixture
            .data
            .send_seat_message(
                seat,
                "Say only: Started reply".to_owned(),
                submitted_run,
                None,
            )
            .await
            .unwrap();
        let super::super::super::SeatMessageResult::Started(started) = result else {
            panic!("new seat work should start immediately");
        };
        assert_eq!(started.run, submitted_run);
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("the provider started the submitted run");
        fixture.provider_release.notify_one();

        let completion = tokio::time::timeout(Duration::from_secs(5), started.completion)
            .await
            .expect("the exact submitted run completes")
            .expect("run completion remains observable")
            .expect("the exact submitted run succeeds");
        assert_eq!(completion, RunState::Completed);
        let record = fixture
            .runtime
            .run_record(Some(fixture.project), submitted_run)
            .await
            .unwrap()
            .expect("the exact submitted run remains readable");
        assert_eq!(record.state, RunState::Completed);

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}
