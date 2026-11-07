use super::*;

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
            super::super::ProjectCommandError::Runtime(error) => error,
            super::super::ProjectCommandError::ExecutorStopped => {
                panic!("fixture executor is running")
            }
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
    let answer = super::super::test_support::create_routed_question(&fixture.data);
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
    let project = super::super::test_support::create_host_project(&first).project();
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
        Some(super::super::ProjectRecoveryIssue::ContextUnavailable)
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
