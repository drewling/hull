use self::fixtures::ComposerStartFixture;
use super::{
    MAX_ACTIVE_READS, ProjectListLoadOutcome, ProjectLoadError, ProjectLoadOutcome,
    ProjectSelection, ProjectSelectionEpoch, ReadAdmission, ReadTracker, RuntimeHost,
    expand_registered_prompt_command, is_prompt_command, message_blocks, routine_target_guidance,
};
use hull_core::{
    CommandId, ContentBlock, DeliveryPolicy, EventCursor, LearningControls, ModelScope,
    ModelStateRevision, ProjectId, RunId, RunState, Scope, SeatId, TaskId, Timestamp, UserModelId,
    ViewAvailability,
};
use hull_runtime::{CreateWorkInput, ManualAnswerLearningStatus, RuntimeCommand, ShutdownMode};
use std::{
    fs,
    future::Future,
    sync::Arc,
    task::{Context, Poll, Waker},
    thread,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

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
fn available_seat_without_live_generation_keeps_followup_send_eligible() {
    assert_eq!(
        super::seat_message::generation_precondition(&ViewAvailability::Available(None)),
        Ok(None)
    );
    assert!(super::seat_message::generation_precondition(&ViewAvailability::Unavailable).is_err());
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
        assert_eq!(seat.generation, ViewAvailability::Available(None));

        let followup = fixture
            .data
            .send_seat_message(
                seat,
                "Add a banana to the grocery list".into(),
                hull_core::RunId::new(),
            )
            .await
            .expect("an ordinary follow-up can start on the idle seat");
        let super::super::SeatMessageResult::Started(followup) = followup else {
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
        assert_eq!(seat.generation, ViewAvailability::Available(None));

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
            Ok(super::super::SeatMessageResult::Compacted) => {}
            Ok(_) => panic!("idle-seat /compact did not return the Compacted result"),
            Err(error) => panic!("idle-seat /compact failed: {error}"),
        }

        let after_compaction = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .expect("the seat view reloads after compaction");
        let seat = after_compaction
            .seats
            .iter()
            .find(|seat| seat.seat == fixture.owner)
            .expect("the New Work seat remains available");
        assert_eq!(seat.generation, ViewAvailability::Available(None));
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
}

#[test]
fn compact_rejects_unavailable_generation_snapshot() {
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

    let mut seat = fixture
        .executor
        .block_on(fixture.runtime.seat_view_snapshot(fixture.project, 10))
        .unwrap()
        .seats
        .into_iter()
        .next()
        .expect("the compact test seat is available");
    seat.generation = ViewAvailability::Unavailable;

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
        Err(error) => assert_eq!(
            error,
            "Seat generation is unavailable. Refresh and try again."
        ),
        Ok(_) => panic!("/compact should reach the local compaction handler"),
    }
}

#[path = "fixtures.rs"]
mod fixtures;
#[path = "model_selection_tests.rs"]
mod model_selection_tests;

pub(crate) use self::fixtures::block_on_without_tokio;

#[test]
fn project_home_selection_identity_includes_mission_and_slice_scope() {
    let project = ProjectId::new();
    let mission = hull_core::MissionId::new();
    let slice = hull_core::SliceId::new();
    let request_id = CommandId::new();
    let project_selection = ProjectSelection::new(project, request_id);
    let mission_selection = ProjectSelection::new_with_scope(
        project,
        Some(Scope::new(project, Some(mission), None).unwrap()),
        request_id,
    );
    let slice_selection = ProjectSelection::new_with_scope(
        project,
        Some(Scope::new(project, Some(mission), Some(slice)).unwrap()),
        request_id,
    );

    assert_ne!(project_selection, mission_selection);
    assert_ne!(mission_selection, slice_selection);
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
        let super::super::SeatMessageResult::Started(started) = result else {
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
        let super::super::SeatMessageResult::Started(started) = result else {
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

#[test]
fn project_event_executor_bridge_waits_and_retries_without_tokio_context() {
    let fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let data = fixture.data.clone();
    let runtime = fixture.runtime.clone();
    let handle = fixture.executor.handle().clone();
    let project = fixture.project;
    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        handle.block_on(runtime.submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project,
            name: "Updated from Runtime".into(),
        }))
    });

    let (mut subscription, page) =
        block_on_without_tokio(data.next_project_event_page(subscription))
            .expect("idle event page wait completes on the Runtime executor");
    writer
        .join()
        .expect("Runtime event writer thread joins")
        .expect("Runtime project rename succeeds");
    assert_eq!(page.events.len(), 1);
    assert!(subscription.acknowledge(page.next_cursor));
    block_on_without_tokio(data.wait_for_project_event_retry())
        .expect("retry delay completes without a Tokio context on the caller");

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn unacknowledged_project_event_replays_from_last_ack_after_reconnect() {
    let fixture = ComposerStartFixture::new();
    let last_ack = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(last_ack).unwrap();
    fixture
        .executor
        .block_on(fixture.runtime.submit(RuntimeCommand::RenameProject {
            command_id: CommandId::new(),
            project: fixture.project,
            name: "Changed while consumer is disconnected".into(),
        }))
        .unwrap();

    let (unacked_subscription, first_page) =
        block_on_without_tokio(fixture.data.next_project_event_page(subscription))
            .expect("event page arrives through the Runtime executor bridge");
    assert_eq!(first_page.events.len(), 1);
    let delivered_cursor = first_page.next_cursor;
    drop(unacked_subscription);

    // The consumer saves its reconnect cursor only after apply and acknowledge. Simulate a
    // disconnect after delivery but before ack, then resume from that exact prior cursor.
    let subscription = fixture.data.subscribe_project_events(last_ack).unwrap();
    let (mut reconnected, replayed_page) =
        block_on_without_tokio(fixture.data.next_project_event_page(subscription))
            .expect("the unacknowledged page replays from the last saved cursor");
    assert_eq!(replayed_page.next_cursor, delivered_cursor);
    assert_eq!(replayed_page.events.len(), 1);
    assert!(reconnected.acknowledge(replayed_page.next_cursor));

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn dropping_project_event_wait_releases_runtime_read_admission() {
    let mut fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let (wait_started, waiting) = std::sync::mpsc::channel();
    fixture.data.signal_event_page_wait_for_test(wait_started);
    {
        let mut wait = Box::pin(fixture.data.next_project_event_page(subscription));
        let mut context = Context::from_waker(Waker::noop());
        assert!(matches!(wait.as_mut().poll(&mut context), Poll::Pending));
        waiting
            .recv_timeout(Duration::from_secs(2))
            .expect("Runtime worker reached the caught-up page wait before cancellation");
    }

    fixture
        .executor
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                fixture.data.tracker.close_and_drain(),
            )
            .await
        })
        .expect("dropping the GPUI-side wait cancels its Runtime worker and releases admission");
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn idle_project_event_wait_leaves_foreground_read_capacity_available() {
    let mut fixture = ComposerStartFixture::new();
    let cursor = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .events_after(fixture.project, EventCursor::ZERO),
        )
        .unwrap()
        .next_cursor;
    let subscription = fixture.data.subscribe_project_events(cursor).unwrap();
    let (wait_started, waiting) = std::sync::mpsc::channel();
    fixture.data.signal_event_page_wait_for_test(wait_started);
    let mut wait = Box::pin(fixture.data.next_project_event_page(subscription));
    let mut context = Context::from_waker(Waker::noop());
    assert!(matches!(wait.as_mut().poll(&mut context), Poll::Pending));
    waiting
        .recv_timeout(Duration::from_secs(2))
        .expect("Runtime worker is parked in next_page at the caught-up cursor");

    let selection = ProjectSelection::new(fixture.project, CommandId::new());
    let outcome = block_on_without_tokio(fixture.data.load_project_home(selection));
    assert_eq!(outcome.selection, selection);
    assert!(!matches!(outcome.seat_view, Err(ProjectLoadError::Busy)));

    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match fixture.data.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => panic!("idle event wait must not consume loader capacity"),
            ReadAdmission::Closed => panic!("fixture Runtime is accepting reads"),
        })
        .collect();
    assert!(matches!(fixture.data.tracker.begin(), ReadAdmission::Busy));
    drop(guards);
    drop(wait);

    fixture
        .executor
        .block_on(async { fixture.data.tracker.close_and_drain().await });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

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
    assert_eq!(
        fixture.data.resolve_start_route().err().as_deref(),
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
        Ok(super::WorkStartOutcome::Queued { project, owner })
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
            super::super::WorkStartOutcome::Started(started) => started,
            super::super::WorkStartOutcome::Queued { .. } => panic!("work should start"),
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
        let super::super::WorkStartOutcome::Started(started) = started else {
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
fn new_work_start_keeps_runtime_cause_until_ui_presentation() {
    use std::error::Error;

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
    assert!(matches!(
        error
            .source()
            .and_then(|source| source.downcast_ref::<hull_runtime::RuntimeError>()),
        Some(hull_runtime::RuntimeError::ShuttingDown)
    ));
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn archive_after_project_selection_shows_unarchive_recovery_instead_of_retry() {
    use std::error::Error;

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
    let runtime_error = error
        .source()
        .and_then(|source| source.downcast_ref::<hull_runtime::RuntimeError>())
        .expect("the typed Runtime cause remains available");
    assert!(runtime_error.is_project_archived());

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .expect("fixture Runtime shuts down cleanly");
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn stale_routine_mutation_surfaces_revision_conflict_for_refresh() {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineRevision,
    };
    use hull_runtime::{CreateRoutineInput, EditRoutineInput, SetRoutinePausedInput};

    let fixture = ComposerStartFixture::new();
    fixture.executor.block_on(async {
        let seat = SeatId::new();
        fixture
            .runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: fixture.project,
                seat,
                name: "Routine worker".to_owned(),
                role: "worker".to_owned(),
            })
            .await
            .expect("routine target is created");
        let authored = fixture
            .runtime
            .author_routine_input(fixture.project, "Complete the scheduled task".to_owned())
            .await
            .expect("routine input is authored");
        let now = Timestamp::now();
        let routine = hull_core::RoutineId::new();
        let definition = RoutineDefinition {
            id: routine,
            revision: RoutineRevision::FIRST,
            scope: Scope::new(fixture.project, None, None).unwrap(),
            target: seat,
            work: PinnedRoutineWork {
                outcome: "Complete the task".into(),
                done_condition: "The result is recorded".into(),
                payload: authored.payload,
                source_revision: authored.source_revision,
            },
            recurrence: Recurrence::OneOff { at: now },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        fixture
            .runtime
            .create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: now,
                definition: definition.clone(),
            })
            .await
            .expect("routine is created");

        let mut newer_definition = definition;
        newer_definition.revision = RoutineRevision::FIRST.next().unwrap();
        newer_definition.work.outcome = "Complete the revised task".into();
        fixture
            .runtime
            .edit_routine(EditRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                scheduled_at: Timestamp::now(),
                definition: newer_definition,
            })
            .await
            .expect("another surface saves a newer revision");

        let outcome = fixture
            .data
            .set_routine_paused(
                ProjectSelection::new(fixture.project, CommandId::new()),
                SetRoutinePausedInput {
                    command_id: CommandId::new(),
                    routine,
                    expected_revision: RoutineRevision::FIRST,
                    paused_at: Timestamp::now(),
                    paused: true,
                },
            )
            .await;
        let error = outcome
            .result
            .expect_err("a mutation based on an old revision is rejected");
        let runtime_error = match &error {
            super::ProjectCommandError::Runtime(error) => error,
            super::ProjectCommandError::ExecutorStopped => panic!("fixture executor is running"),
        };
        assert!(runtime_error.is_revision_conflict());
        assert!(crate::routines_view::is_routine_revision_conflict(&error));
    });
}

#[test]
fn unavailable_model_update_is_project_only_and_creates_no_task() {
    let mut fixture = ComposerStartFixture::new();
    let model = UserModelId::new();

    let owner_global = fixture.executor.block_on(fixture.data.update_user_model(
        model,
        ModelScope::OwnerGlobal,
        ModelStateRevision::new(0),
    ));
    assert!(owner_global.task.is_none());
    assert_eq!(
        match owner_global.result {
            Err(error) => error,
            Ok(_) => panic!("owner-global models are not rebuilt through this action"),
        },
        "Rebuilding is available for this project only."
    );

    fixture.data.route_settings.route_summaries[0].has_credential_metadata = false;
    let missing_auth = fixture.executor.block_on(fixture.data.update_user_model(
        model,
        ModelScope::Project(fixture.project),
        ModelStateRevision::new(0),
    ));
    assert!(missing_auth.task.is_none());
    assert_eq!(
        match missing_auth.result {
            Err(error) => error,
            Ok(_) => panic!("missing route credentials must prevent a rebuild"),
        },
        "Sign in to OpenAI to start work."
    );

    let tasks = fixture
        .executor
        .block_on(fixture.runtime.snapshot(fixture.project))
        .unwrap()
        .tasks;
    let seats = fixture
        .executor
        .block_on(fixture.runtime.seat_view_snapshot(fixture.project, 10))
        .unwrap()
        .seats;
    assert!(tasks.is_empty(), "rejected updates leave no orphan task");
    assert!(seats.is_empty(), "rejected updates do not create a seat");

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn configured_route_update_creates_exactly_one_rebuild_task() {
    let fixture = ComposerStartFixture::new();
    let scope = ModelScope::Project(fixture.project);
    let answer = super::test_support::create_routed_question(&fixture.data);
    fixture.executor.block_on(async {
        let model = fixture
            .runtime
            .get_or_create_default_user_model(scope.clone())
            .await
            .unwrap();
        fixture
            .runtime
            .set_user_model_controls(
                CommandId::new(),
                model.model,
                scope.clone(),
                model.state_revision,
                LearningControls::new(true, true),
            )
            .await
            .unwrap();
        let submission = fixture
            .runtime
            .answer_decision_with_learning(answer)
            .await
            .unwrap();
        assert_eq!(submission.learning, ManualAnswerLearningStatus::Drained);
        let snapshot = fixture
            .runtime
            .user_model_snapshot(model.model, scope.clone())
            .await
            .unwrap();
        fixture.provider_release.notify_one();
        let outcome = fixture
            .data
            .update_user_model(model.model, scope, snapshot.state_revision)
            .await;
        let task = outcome
            .task
            .expect("configured route admits the rebuild task");
        let tasks = fixture
            .runtime
            .snapshot(fixture.project)
            .await
            .unwrap()
            .tasks;
        let rebuilds = tasks
            .iter()
            .filter(|entry| entry.title == "Rebuild the user model")
            .collect::<Vec<_>>();
        assert_eq!(rebuilds.len(), 1);
        assert_eq!(rebuilds[0].id, task);
    });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn start_selects_its_auto_created_seat_after_roster_refresh() {
    let fixture = ComposerStartFixture::new();
    let authored = "Say only: Started reply";

    fixture.executor.block_on(async {
        let mut started = fixture
            .data
            .start_work(fixture.plan(authored))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), fixture.provider_started.notified())
            .await
            .expect("provider received the started run");
        assert!(
            fixture
                .requested
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|request| request.contains(authored)),
            "the provider request includes the authored instruction alongside system guidance"
        );
        let mut competing_plan = fixture.plan("A second prompt");
        competing_plan.create.task = TaskId::new();
        competing_plan.explicit_seat = Some(fixture.owner);
        let competing_start = fixture.data.start_work(competing_plan).await;
        assert!(matches!(
            competing_start,
            Err(error) if error.to_string().contains("A seat could not be prepared")
        ));
        let active = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap();
        assert!(matches!(
            active.seats[0].current_run,
            ViewAvailability::Available(Some(run)) if run == started.run
        ));
        let mut started_seat_to_select = Some(started.owner.to_string());
        let refreshed_roster = crate::fixtures::AppSnapshot::from_runtime(
            fixture.data.project_name().to_owned(),
            active,
        );
        assert_eq!(
            crate::shell::selected_seat_position(
                &refreshed_roster.seats,
                &mut started_seat_to_select,
                None,
            ),
            Some(0),
            "the real Start result selects its auto-created owner in the refreshed roster"
        );

        let output = tokio::time::timeout(Duration::from_secs(5), started.provisional.recv())
            .await
            .expect("provisional output arrives")
            .unwrap();
        assert_eq!(output.run, started.run);
        fixture.provider_release.notify_one();
        started.completion.await.unwrap().unwrap();

        let transcript = fixture
            .runtime
            .transcript_content_page(fixture.project, started.run, None, 10, 16_384)
            .await
            .unwrap();
        assert!(transcript.blocks.iter().any(|block| matches!(
            block.message.content(),
            [ContentBlock::Text { text }] if text == "Started reply"
        )));
        let completed = fixture
            .runtime
            .seat_view_snapshot(fixture.project, 10)
            .await
            .unwrap();
        assert!(matches!(
            completed.seats[0].current_run,
            ViewAvailability::Available(None)
        ));
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    });
    drop(fixture.data);
    drop(fixture.runtime);
    drop(fixture.executor);
}

#[test]
fn failed_reads_keep_the_selection_token_for_staleness_checks() {
    let mut selections = ProjectSelectionEpoch::default();
    let selection = selections.select(ProjectId::new());
    let failed = ProjectLoadOutcome {
        selection,
        result: Err(ProjectLoadError::from(
            hull_runtime::RuntimeError::ShuttingDown,
        )),
    };
    assert_eq!(failed.selection, selection);
    assert!(failed.result.is_err());
}

#[test]
fn project_adapter_lists_creates_and_rebinds_without_another_host() {
    let root = std::env::temp_dir().join(format!("hull-project-list-{}", Uuid::now_v7()));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).expect("workspace folder exists");
    let commands = workspace.join(".agents/commands");
    fs::create_dir_all(&commands).expect("command folder exists");
    let command_name = format!("project-scope-{}", Uuid::now_v7());
    fs::write(
        commands.join(format!("{command_name}.md")),
        "Review $ARGUMENTS",
    )
    .expect("project command exists");
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = host.data();
    let listed = block_on_without_tokio(data.load_projects(0, 10));
    assert_eq!(listed.offset, 0);
    let initial = listed.result.unwrap().projects;
    assert_eq!(initial.len(), 0);
    assert!(host.selected_project_data().is_none());
    assert!(!root.join("project-id").exists());

    let project = ProjectId::new();
    let command = RuntimeCommand::CreateProject {
        command_id: CommandId::new(),
        project,
        name: "Selected workspace".into(),
        root: Some(workspace.clone()),
    };
    block_on_without_tokio(data.submit_project_command(command))
        .expect("project creation succeeds");
    let listed: ProjectListLoadOutcome = block_on_without_tokio(data.load_projects(0, 10));
    let projects = listed.result.unwrap().projects;
    let selected_item = projects.iter().find(|item| item.id == project).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(
        selected_item.root.as_deref(),
        Some(fs::canonicalize(&workspace).unwrap().as_path())
    );

    let selected = data.for_project(project, selected_item.name.clone());
    assert_eq!(selected.project(), project);
    assert_eq!(selected.project_name(), "Selected workspace");
    let selected_registry = block_on_without_tokio(selected.discover_commands())
        .expect("selected project commands load");
    assert_eq!(
        selected_registry.project_root(),
        Some(fs::canonicalize(&workspace).unwrap().as_path())
    );
    assert!(
        selected_registry
            .entries()
            .iter()
            .any(|entry| entry.name == command_name)
    );
    let selection = ProjectSelection::new(project, CommandId::new());
    let loaded = block_on_without_tokio(selected.load_project(selection));
    let seats = loaded
        .result
        .expect("project loads and provisions its lead")
        .seats;
    assert_eq!(seats.len(), 1);
    assert_eq!(seats[0].display_name, "Lead");

    drop(selected);
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn empty_host_preserves_chat_draft_without_creating_a_project() {
    let root = tempfile::tempdir().expect("isolated host directory");
    let mut host = RuntimeHost::start_at(root.path().to_path_buf()).expect("empty host starts");
    assert!(host.selected_project_data().is_none());
    assert!(!root.path().join("project-id").exists());
    let data = host.data();
    let projects = block_on_without_tokio(data.load_projects(0, 10));
    assert_eq!(projects.result.unwrap().projects.len(), 0);
    let chat = host.hull_conversation_controller();
    assert_eq!(block_on_without_tokio(chat.load()).unwrap().len(), 0);
    block_on_without_tokio(chat.save_draft(1, "Independent host draft".into())).unwrap();
    drop(chat);
    drop(data);
    host.shutdown_and_join();
    drop(host);

    let mut reopened =
        RuntimeHost::start_at(root.path().to_path_buf()).expect("host restarts without a project");
    assert!(reopened.selected_project_data().is_none());
    let chat = reopened.hull_conversation_controller();
    assert_eq!(
        block_on_without_tokio(chat.load_draft()).unwrap().text,
        "Independent host draft"
    );
    let projects = block_on_without_tokio(reopened.data().load_projects(0, 10));
    assert_eq!(projects.result.unwrap().projects.len(), 0);
    assert!(!root.path().join("project-id").exists());
    drop(chat);
    reopened.shutdown_and_join();
}

#[test]
fn broken_project_mcp_leaves_host_chat_available() {
    let root = tempfile::tempdir().expect("isolated host directory");
    let mut first = RuntimeHost::start_at(root.path().to_path_buf()).expect("host starts");
    let project = super::test_support::create_host_project(&first).project();
    fs::write(root.path().join("test-project/.mcp.json"), "{").unwrap();
    first.shutdown_and_join();
    drop(first);

    let mut host = RuntimeHost::start_at(root.path().to_path_buf())
        .expect("bad project MCP cannot block host startup");
    let selected = host
        .selected_project_data()
        .expect("saved project selection remains available");
    assert_eq!(selected.project(), project);
    assert!(
        block_on_without_tokio(selected.ensure_project_context()).is_err(),
        "project context fails closed"
    );
    let outcome = block_on_without_tokio(
        selected.load_project_home(ProjectSelection::new(project, CommandId::new())),
    );
    assert!(outcome.roster.is_ok(), "Project Home remains readable");
    assert_eq!(
        outcome.recovery_issue,
        Some(super::ProjectRecoveryIssue::ContextUnavailable)
    );

    let chat = host.hull_conversation_controller();
    block_on_without_tokio(chat.save_draft(1, "Host still available".into())).unwrap();
    assert_eq!(
        block_on_without_tokio(chat.load_draft()).unwrap().text,
        "Host still available"
    );
    drop(chat);
    drop(selected);
    host.shutdown_and_join();
}

#[test]
fn shared_read_admission_is_bounded_under_concurrent_callers() {
    let tracker = Arc::new(ReadTracker::new());
    let guards = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ready = Arc::new(std::sync::Barrier::new(16));
    let mut threads = Vec::new();

    for _ in 0..16 {
        let tracker = tracker.clone();
        let guards = guards.clone();
        let ready = ready.clone();
        threads.push(thread::spawn(move || {
            ready.wait();
            if let ReadAdmission::Acquired(guard) = tracker.begin() {
                guards
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(guard);
            }
        }));
    }

    for thread in threads {
        thread.join().expect("admission worker completes");
    }
    let mut guards = guards
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guards.len(), MAX_ACTIVE_READS);
    assert_eq!(
        tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active,
        MAX_ACTIVE_READS
    );
    assert!(matches!(tracker.begin(), ReadAdmission::Busy));
    drop(guards.drain(..));
    assert_eq!(
        tracker
            .reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active,
        0
    );
}

#[test]
fn busy_read_keeps_the_original_selection_token() {
    let root = std::env::temp_dir().join(format!("hull-u2b-busy-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::test_support::create_host_project(&host);
    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match data.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            _ => panic!("read slot should be available"),
        })
        .collect();
    let selection = ProjectSelection::new(data.project(), CommandId::new());

    let outcome = block_on_without_tokio(data.load_project(selection));
    assert_eq!(outcome.selection, selection);
    assert!(matches!(outcome.result, Err(ProjectLoadError::Busy)));

    drop(guards);
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn capacity_waiter_wakes_and_shutdown_closes_before_drain() {
    let tracker = Arc::new(ReadTracker::new());
    let mut guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            _ => panic!("read slot should be available"),
        })
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");

    runtime.block_on(async {
        let waiting_tracker = tracker.clone();
        let waiter = tokio::spawn(async move { waiting_tracker.wait_for_capacity().await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        drop(guards.pop());
        assert!(waiter.await.expect("capacity waiter completes"));

        let cancellation = CancellationToken::new();
        let guard = tracker
            .begin_cancellable_operation(cancellation.clone())
            .expect("host send is admitted before shutdown");
        let second_cancellation = CancellationToken::new();
        let second_guard = tracker
            .begin_cancellable_operation(second_cancellation.clone())
            .expect("second host send is admitted before shutdown");
        let closing_tracker = tracker.clone();
        let closer = tokio::spawn(async move { closing_tracker.close_and_drain().await });
        tokio::task::yield_now().await;
        assert!(matches!(tracker.begin(), ReadAdmission::Closed));
        assert!(cancellation.is_cancelled());
        assert!(second_cancellation.is_cancelled());
        assert!(
            tracker
                .begin_cancellable_operation(CancellationToken::new())
                .is_none()
        );
        assert!(!closer.is_finished());
        drop(guard);
        drop(second_guard);
        drop(guards);
        closer.await.expect("shutdown drain completes");
        assert!(
            tracker
                .reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .cancellable
                .is_empty()
        );
    });
}

#[test]
fn host_admission_stays_open_until_stop_then_drains_before_wake_join() {
    let tracker = Arc::new(ReadTracker::new());
    let admission = tracker
        .begin_operation()
        .expect("host accepts operations after startup");
    drop(admission);
    let cancellation = CancellationToken::new();
    let guard = tracker
        .begin_cancellable_operation(cancellation.clone())
        .expect("host accepts a send before shutdown");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");

    runtime.block_on(async {
        let (stop, stop_rx) = tokio::sync::oneshot::channel();
        let (wake_stop, wake_stop_rx) = tokio::sync::oneshot::channel();
        let (wake_started, wake_started_rx) = tokio::sync::oneshot::channel();
        let (wake_release, wake_release_rx) = tokio::sync::oneshot::channel();
        let wake_consumer = tokio::spawn(async move {
            let _ = wake_started.send(());
            let _ = wake_stop_rx.await;
            let _ = wake_release_rx.await;
        });
        wake_started_rx
            .await
            .expect("wake consumer starts after host startup");

        let closing_tracker = tracker.clone();
        let closer = tokio::spawn(async move {
            super::runtime_host::stop_host_and_drain(
                &closing_tracker,
                stop_rx,
                wake_stop,
                wake_consumer,
            )
            .await;
        });
        tokio::task::yield_now().await;
        assert!(
            !cancellation.is_cancelled(),
            "startup must not close the tracker or cancel active sends"
        );
        assert!(
            tracker.begin_operation().is_some(),
            "host remains available before stop"
        );
        stop.send(()).expect("host shutdown is requested");
        tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
            .await
            .expect("host shutdown cancels active sends after stop");
        drop(guard);
        assert!(
            tracker.begin_operation().is_none(),
            "host rejects new operations after shutdown starts"
        );
        tokio::task::yield_now().await;
        assert!(
            !closer.is_finished(),
            "shutdown drains sends before waiting for the wake consumer"
        );

        wake_release
            .send(())
            .expect("wake consumer is released by the test");
        closer
            .await
            .expect("host shutdown completes after consumer exits");
    });
}

#[test]
fn old_project_reads_are_stale_after_switch_and_reselect() {
    let mut selections = ProjectSelectionEpoch::default();
    let project = ProjectId::new();
    let first = selections.select(project);
    let other = selections.select(ProjectId::new());
    let second = selections.select(project);
    assert!(!selections.is_current(first));
    assert!(!selections.is_current(other));
    assert!(selections.is_current(second));
}

#[test]
fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(data.load_project(selection));
    assert!(loaded.result.is_ok());
    assert_eq!(loaded.selection, selection);

    let missing = ProjectSelection::new(ProjectId::new(), CommandId::new());
    let failed = block_on_without_tokio(data.load_project(missing));
    assert!(matches!(failed.result, Err(ProjectLoadError::Runtime(_))));

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn app_runtime_does_not_start_with_invalid_provider_routes() {
    let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).expect("app data directory exists");
    fs::write(root.join("provider-routes.json"), b"not valid route config")
        .expect("invalid provider routes are written");

    let Err(error) = RuntimeHost::start_at(root.clone()) else {
        panic!("invalid routes must prevent Runtime startup");
    };
    assert_eq!(error, "Provider route configuration could not be loaded");

    fs::remove_dir_all(root).expect("failed Runtime startup released the database");
}
