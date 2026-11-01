use self::fixtures::ComposerStartFixture;
use super::{
    ProjectLoadError, ProjectLoadOutcome,
    ProjectSelection, ProjectSelectionEpoch, RuntimeHost,
};
use hull_core::{
    CommandId, ContentBlock, EventCursor, ProjectId, Scope, SeatId, TaskId, Timestamp, ViewAvailability,
};
use hull_runtime::{RuntimeCommand, ShutdownMode};
use std::{
    fs,
    time::Duration,
};

#[path = "fixtures.rs"]
mod fixtures;
#[path = "model_selection_tests.rs"]
mod model_selection_tests;

pub(crate) use self::fixtures::block_on_without_tokio;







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
    fs::remove_dir_all(fixture.root).unwrap();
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
    fs::remove_dir_all(fixture.root).expect("fixture directory is removed");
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
    fs::remove_dir_all(fixture.root).unwrap();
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




