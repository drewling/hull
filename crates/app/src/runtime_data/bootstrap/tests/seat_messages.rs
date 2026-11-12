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
                seat: hull_core::SeatId::HULL_LEAD,
            },
            None,
            "saved draft".to_owned(),
            hull_core::RunId::new(),
        ));
    assert!(
        matches!(result, Err(error) if error == "Couldn't confirm the message. Check the transcript before sending again.")
    );
}

#[test]
fn seat_prompt_command_expansion_precedes_the_preserved_invocation() {
    let invocation = "  /review src/main.rs";
    assert!(is_prompt_command(invocation));
    assert!(!is_prompt_command("Please review src/main.rs"));

    assert_eq!(
        message_blocks(
            Some("<hull-command name=\"/review\">Review this file</hull-command>".into()),
            invocation.to_owned(),
        ),
        vec![
            ContentBlock::Text {
                text: "<hull-command name=\"/review\">Review this file</hull-command>".into(),
            },
            ContentBlock::Text {
                text: invocation.to_owned(),
            },
        ]
    );
}

#[test]
fn built_in_slash_commands_and_path_like_text_skip_prompt_expansion() {
    let registry = hull_runtime::commands::CommandRegistry::discover(
        None,
        None,
        &hull_runtime::skills::SkillRegistry::default(),
    );

    assert_eq!(
        expand_registered_prompt_command(&registry, "/compact").unwrap(),
        None,
        "/compact should reach seat-message built-in handling"
    );
    assert_eq!(
        expand_registered_prompt_command(&registry, "/Users/x/file.rs look").unwrap(),
        None,
        "path-like slash text should remain an ordinary seat message"
    );
}

#[test]
fn malformed_registered_prompt_arguments_are_distinguished_from_builtins() {
    let temp = tempfile::tempdir().unwrap();
    let command_path = temp.path().join(".agents/commands/review.md");
    std::fs::create_dir_all(command_path.parent().unwrap()).unwrap();
    std::fs::write(&command_path, "Review $1").unwrap();
    let registry = hull_runtime::commands::CommandRegistry::discover(
        Some(temp.path()),
        None,
        &hull_runtime::skills::SkillRegistry::default(),
    );

    assert_eq!(
        expand_registered_prompt_command(&registry, "  /review 'unclosed"),
        Err(
            "Command arguments could not be read. Check the quoting and required arguments."
                .to_owned()
        )
    );
    assert_eq!(
        expand_registered_prompt_command(&registry, "/compact 'free form"),
        Ok(None),
        "built-in free-form guidance is not parsed as a prompt command"
    );
}

#[test]
fn malformed_registered_prompt_arguments_do_not_reach_the_provider() {
    let fixture = ComposerStartFixture::new();
    let command_path = fixture.root.join(".agents/commands/review.md");
    std::fs::create_dir_all(command_path.parent().unwrap()).unwrap();
    std::fs::write(&command_path, "Review $1").unwrap();

    let result = fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                CommandId::new(),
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
            .send_seat_message(seat, "  /review 'unclosed".into(), hull_core::RunId::new())
            .await
    });

    assert!(matches!(
        result,
        Err(error)
            if error == "Command arguments could not be read. Check the quoting and required arguments."
    ));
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
            .start_work(fixture.plan(&authored_context))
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

        let send = fixture
            .data
            .send_seat_message(seat, "/compact".into(), hull_core::RunId::new());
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
fn compaction_failure_keeps_uncertain_outcome_guidance() {
    let fixture = ComposerStartFixture::new();
    fixture
        .executor
        .block_on(fixture.runtime.create_seat(
            CommandId::new(),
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
    ));
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();

    match result {
        Err(error) => assert!(
            error.contains("Compaction failed for")
                && error.contains("The provider may have received the request")
                && error.contains("the summary may already be saved")
                && !error.contains("checkpoint receipt"),
            "unexpected compaction error: {error}"
        ),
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
                CommandId::new(),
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

#[test]
fn seat_message_run_id_matches_its_completed_runtime_event() {
    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        fixture
            .runtime
            .create_seat(
                CommandId::new(),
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
        let cursor = fixture
            .runtime
            .events_after(fixture.project, EventCursor::ZERO)
            .await
            .unwrap()
            .next_cursor;
        let submitted_run = RunId::new();
        let result = fixture
            .data
            .send_seat_message(seat, "Say only: Started reply".to_owned(), submitted_run)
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
        let page = fixture
            .runtime
            .events_after(fixture.project, cursor)
            .await
            .unwrap();
        assert!(
            page.events.iter().any(|envelope| {
                matches!(
                    &envelope.event,
                    hull_core::DomainEvent::RunTransitioned {
                        run,
                        state: RunState::Completed
                    } if *run == submitted_run
                )
            }),
            "the exact submitted run reaches Completed"
        );

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}
