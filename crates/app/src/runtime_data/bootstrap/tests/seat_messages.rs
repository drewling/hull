use super::*;

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises admission, streaming, queueing and cancellation through one host facade."
)]
fn project_free_send_admits_streams_and_queues_before_completion() {
    use hull_runtime::{
        ConfiguredRouteSummary, HostProviderRouteSettings, ProviderId, ProviderRegistration, Route,
        RouteId, Store,
        testing::{ScriptedProvider, text_turn},
    };
    use std::sync::Arc;

    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("first reply"), text_turn("second reply")])
            .with_gate(started.clone(), release.clone()),
    );
    let route_id = RouteId::from("host-route");
    let source = hull_core::SourceRevision::new(
        hull_core::ProjectRelativePath::new("routes/host.toml").unwrap(),
        hull_core::ContentHash::sha256(b"host route"),
    );
    let runtime = hull_runtime::Runtime::new(
        Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route_id.clone(),
            ProviderId::from("scripted"),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: ProviderId::from("scripted"),
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let settings = HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_source: Some(source),
        request_defaults: vec![],
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id,
            provider_id: "scripted".into(),
            model: "model".into(),
            provider_name: "OpenAI",
            oauth_provider: None,
            authentication_configured: true,
        }],
    };
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();
    let data = super::super::RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        ProjectId::new(),
        settings,
    );
    let target = crate::seat_view::SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    executor.block_on(async {
        let (mut admissions, provisional) = data.subscribe_run_streams();
        let first = RunId::new();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            data.send_seat_message(target, None, "first".into(), first),
        )
        .await
        .expect("admission precedes provider completion")
        .unwrap();
        let super::super::super::SeatMessageResult::Started(mut first_run) = result else {
            panic!("first run starts")
        };
        assert_eq!(first_run.run, first);
        let admitted = admissions.recv().await.unwrap();
        assert_eq!(admitted.run, first);
        assert_eq!(admitted.project, None);
        drop(first_run.tool_activity.take());
        let mut observed = data.observe_admitted_run(admitted, provisional).unwrap();
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        let boundary = first_run.provisional.recv().await.unwrap();
        assert_eq!(boundary.run, first);
        assert_eq!(
            boundary.context_usage,
            Some(hull_runtime::ContextUsage::default())
        );
        let observed_boundary = observed.provisional.recv().await.unwrap();
        assert_eq!(observed_boundary.context_usage, boundary.context_usage);
        let output = tokio::time::timeout(Duration::from_secs(5), first_run.provisional.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((output.run, output.text.as_str()), (first, "first reply"));
        let observed_output = observed.provisional.recv().await.unwrap();
        assert_eq!(
            observed_output.text, "first reply",
            "observers retain output published before admission is handled"
        );
        assert!(matches!(
            first_run.completion.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        let second = RunId::new();
        let queued_data = data.clone();
        let queued = tokio::spawn(async move {
            queued_data
                .send_seat_message(target, None, "second".into(), second)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!queued.is_finished(), "queued message waits for admission");
        release.notify_one();
        first_run.completion.await.unwrap().unwrap();
        assert_eq!(
            observed.completion.await.unwrap().unwrap(),
            RunState::Completed
        );
        let result = tokio::time::timeout(Duration::from_secs(5), queued)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let super::super::super::SeatMessageResult::Started(mut second_run) = result else {
            panic!("queued run starts")
        };
        assert_eq!(second_run.run, second);
        let admitted = admissions.recv().await.unwrap();
        assert_eq!(admitted.run, second);
        drop(second_run.tool_activity.take());
        let (_, provisional) = data.subscribe_run_streams();
        let observed = data.observe_admitted_run(admitted, provisional).unwrap();
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        data.cancel_run(CommandId::new(), second).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), second_run.completion)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(
            observed.completion.await.unwrap().unwrap(),
            RunState::Cancelled
        );
        assert_eq!(provider.request_count(), 2);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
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
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: fixture.project,
                seat: fixture.owner,
                name: "Reviewer".into(),
                role: "worker".into(),
            })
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
    assert!(fixture.requested.lock().unwrap().is_none());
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
        .block_on(fixture.runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project: fixture.project,
            seat: fixture.owner,
            name: "Compact test".into(),
            role: "worker".into(),
        }))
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
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: fixture.project,
                seat: requested_seat,
                name: "Support triage".to_owned(),
                role: "worker".to_owned(),
            })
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

        let (sent_to, result) = fixture
            .data
            .send_routine_intent_to_lead(
                "Review support tickets monthly".to_owned(),
                Some(requested_seat),
            )
            .await
            .unwrap();
        assert_eq!(sent_to, lead);
        let super::super::super::SeatMessageResult::Started(started) = result else {
            panic!("new project lead work should start immediately");
        };
        assert_eq!(started.owner, lead);

        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fixture.provider_started.notified(),
        )
        .await
        .expect("the project lead receives the prompt");
        let observed = fixture.requested.lock().unwrap().clone().unwrap();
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
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: fixture.project,
                seat: fixture.owner,
                name: "Builder".to_owned(),
                role: "worker".to_owned(),
            })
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

        tokio::time::timeout(Duration::from_secs(5), async {
            let mut cursor = cursor;
            loop {
                let page = fixture
                    .runtime
                    .events_after(fixture.project, cursor)
                    .await
                    .unwrap();
                if page.events.iter().any(|envelope| {
                    matches!(
                        &envelope.event,
                        hull_core::DomainEvent::RunTransitioned {
                            run,
                            state: RunState::Completed
                        } if *run == submitted_run
                    )
                }) {
                    break;
                }
                cursor = page.next_cursor;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the exact submitted run reaches Completed");

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}
