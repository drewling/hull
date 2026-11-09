use super::presentation::{editor_frequency_label, recurrence_zone_name};
use super::{
    FrequencyChange, RoutinePagingState, command_submission_allowed, edited_recurring_recurrence,
    parse_clock, run_now_blocked_reason, unchanged_one_off,
};
use gpui::{AppContext as _, prelude::*};
use hull_core::{Recurrence, Timestamp};

fn wait_for_routine_view_idle(
    executor: &tokio::runtime::Runtime,
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        let idle = window.update(|_, cx| {
            let view = view.read(cx);
            !view.state.loading && !view.mutation_busy
        });
        if idle {
            return;
        }
        let status = window.update(|_, cx| {
                let view = view.read(cx);
                format!(
                    "loading={}, mutation_busy={}, pending_author={}, pending_command={}, rows={}, load_error={}",
                    view.state.loading,
                    view.mutation_busy,
                    view.pending_author.is_some(),
                    view.pending_command.is_some(),
                    view.state.rows.len(),
                    view.state.error,
                )
            });
        assert!(
            std::time::Instant::now() < deadline,
            "routine view did not finish: {status}"
        );
    }
}

fn wait_for_routine_rows(
    executor: &tokio::runtime::Runtime,
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
    expected_rows: usize,
    timeout: std::time::Duration,
    page: &str,
) {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        let (settled, status) = window.update(|_, cx| {
            let view = view.read(cx);
            let settled = view.state.rows.len() == expected_rows
                && !view.state.loading
                && view.state.paging_state == RoutinePagingState::Idle;
            let status = format!(
                "rows={}, loading={}, paging={:?}, error={}",
                view.state.rows.len(),
                view.state.loading,
                view.state.paging_state,
                view.state.error,
            );
            (settled, status)
        });
        if settled {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{page} routine rows did not settle: {status}"
        );
    }
}

#[test]
fn accepted_run_stays_queued_until_its_occurrence_is_projected() {
    use hull_core::{
        CommandId, OccurrenceId, ProjectId, QueueItemId, RoutineId, RunId, TaskId, Timestamp,
    };
    use hull_runtime::{RoutineLastRun, RoutineLastRunState};

    let project = ProjectId::new();
    let routine = RoutineId::new();
    let selection = super::ProjectSelection::new(project, CommandId::new());
    let occurrence = OccurrenceId::new();
    let accepted = Some(super::AcceptedRoutineRun {
        selection,
        routine,
        occurrence,
    });
    let last_run = RoutineLastRun {
        project,
        routine,
        occurrence: OccurrenceId::new(),
        task: TaskId::new(),
        obligation: QueueItemId::new(),
        run: RunId::new(),
        state: RoutineLastRunState::Ok,
        at: Timestamp::now(),
    };

    assert!(super::accepted_run_is_queued(
        accepted, selection, routine, None
    ));
    assert!(super::accepted_run_is_queued(
        accepted,
        selection,
        routine,
        Some(last_run),
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        selection,
        routine,
        Some(RoutineLastRun {
            occurrence,
            ..last_run
        }),
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        super::ProjectSelection::new(ProjectId::new(), CommandId::new()),
        routine,
        None,
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        selection,
        RoutineId::new(),
        None,
    ));
}

#[test]
fn run_now_is_blocked_while_a_command_or_accepted_run_is_pending() {
    assert_eq!(run_now_blocked_reason(false, false), None);
    assert!(run_now_blocked_reason(true, false).is_some());
    assert_eq!(
        run_now_blocked_reason(false, true),
        Some("A Run now request is already queued for this routine.")
    );
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Covers the real Runtime-backed routine list pagination path."
)]
fn later_routine_page_loads_after_the_initial_page(test_cx: &mut gpui::TestAppContext) {
    use std::collections::HashMap;

    use hull_core::{
        CommandId, MissedRunPolicy, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition,
        RoutineId, RoutineRevision, Scope, SeatId, Timestamp, ValidatedZone,
    };
    use hull_runtime::{CreateRoutineInput, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("routines-pagination.sqlite")).expect("fresh test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Routine pagination test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".to_owned(),
            role: "worker".to_owned(),
        }))
        .expect("test seat");
    let authored = executor
        .block_on(runtime.author_routine_input(project, "Complete the task".to_owned()))
        .expect("routine input is authored");
    let zone = ValidatedZone::parse("Etc/UTC").expect("test time zone is available");
    for index in 0..=crate::shell::runtime_data::routines::ROUTINE_PAGE_SIZE {
        let definition = RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(project, None, None).expect("project scope"),
            target: seat,
            work: PinnedRoutineWork {
                outcome: format!("Routine {index}"),
                done_condition: "The result is recorded".to_owned(),
                payload: authored.payload.clone(),
                source_revision: authored.source_revision.clone(),
            },
            recurrence: Recurrence::Daily {
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: zone.clone(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        executor
            .block_on(runtime.create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition,
            }))
            .expect("routine is created");
    }

    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Routine pagination test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            crate::shell::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(crate::fixtures::AppSnapshot::loading(
                        "Routine pagination test".to_owned(),
                    )),
                },
            )
        });
        super::RoutinesView::new(
            data,
            HashMap::from([(seat, "Worker".to_owned())]),
            shell.downgrade(),
            window,
            cx,
        )
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    wait_for_routine_rows(
        &executor,
        window,
        &view,
        crate::shell::runtime_data::routines::ROUTINE_PAGE_SIZE,
        std::time::Duration::from_secs(90),
        "initial page",
    );
    window.update(|_, cx| view.update(cx, super::RoutinesView::load_more_routines));
    wait_for_routine_rows(
        &executor,
        window,
        &view,
        crate::shell::runtime_data::routines::ROUTINE_PAGE_SIZE + 1,
        std::time::Duration::from_secs(30),
        "later page",
    );
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the first routine's mounted authoring and Store persistence path on a fresh Store."
)]
fn creating_the_first_routine_on_a_fresh_store_finishes(test_cx: &mut gpui::TestAppContext) {
    use std::collections::HashMap;

    use hull_core::{CommandId, ProjectId, SeatId};
    use hull_runtime::{Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("routines-fresh.sqlite")).expect("fresh test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Fresh routine test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".to_owned(),
            role: "worker".to_owned(),
        }))
        .expect("test seat");

    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Fresh routine test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            crate::shell::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(crate::fixtures::AppSnapshot::loading(
                        "Fresh routine test".to_owned(),
                    )),
                },
            )
        });
        super::RoutinesView::new(
            data,
            HashMap::from([(seat, "Worker".to_owned())]),
            shell.downgrade(),
            window,
            cx,
        )
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(&executor, window, &view);

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.outcome_input.update(cx, |input, cx| {
                input.set_value("Daily check-in", window, cx);
            });
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Review the team's progress", window, cx);
            });
            view.time_input.update(cx, |input, cx| {
                input.set_value("09:00", window, cx);
            });
            view.weekly = Some(false);
            view.begin_save(window, cx);
        });
    });

    wait_for_routine_view_idle(&executor, window, &view);
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.rows.len(), 1);
        assert_eq!(view.state.rows[0].work.outcome, "Daily check-in");
        assert!(view.pending_command.is_none());
        assert!(view.pending_author.is_none());
        assert!(view.mutation_error.is_none());
    });
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the real mounted Routines edit conflict through refresh and draft review."
)]
fn mounted_stale_edit_refreshes_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    use std::collections::HashMap;

    use hull_core::{
        CommandId, MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition, RoutineId,
        RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use hull_runtime::{CreateRoutineInput, EditRoutineInput, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("routines-conflict.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Routine conflict test".to_owned(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Worker".to_owned(),
            role: "worker".to_owned(),
        }))
        .expect("test seat");
    let authored = executor
        .block_on(runtime.author_routine_input(project, "Complete the task".to_owned()))
        .expect("routine input is authored");
    let now = Timestamp::now();
    let zone = ValidatedZone::parse("Etc/UTC").expect("test time zone is available");
    let routine = RoutineId::new();
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).expect("project scope"),
        target: seat,
        work: PinnedRoutineWork {
            outcome: "Original routine".to_owned(),
            done_condition: "The result is recorded".to_owned(),
            payload: authored.payload,
            source_revision: authored.source_revision,
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: zone.clone(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    };
    executor
        .block_on(runtime.create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: definition.clone(),
        }))
        .expect("routine is created");
    let mut current = definition.clone();
    current.revision = RoutineRevision::FIRST.next().expect("next revision");
    current.work.outcome = "Concurrent update".to_owned();
    current.recurrence = Recurrence::Weekly {
        weekdays: vec![jiff::civil::Weekday::Tuesday],
        at_local: jiff::civil::time(9, 0, 0, 0),
        zone,
    };
    executor
        .block_on(runtime.edit_routine(EditRoutineInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: current,
        }))
        .expect("another surface updates the routine");

    let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Routine conflict test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            crate::shell::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(crate::fixtures::AppSnapshot::loading(
                        "Routine conflict test".to_owned(),
                    )),
                },
            )
        });
        super::RoutinesView::new(
            data,
            HashMap::from([(seat, "Worker".to_owned())]),
            shell.downgrade(),
            window,
            cx,
        )
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(&executor, window, &view);

    let mut draft_definition = definition.clone();
    draft_definition.revision = RoutineRevision::FIRST.next().expect("next revision");
    draft_definition.work.outcome = "My unsaved draft".to_owned();
    let routine_load_gate = std::sync::Arc::new((
        std::sync::atomic::AtomicBool::new(false),
        tokio::sync::Notify::new(),
    ));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.routine_load_gate = Some(routine_load_gate.clone());
            view.editing = Some(definition);
            view.selected_target = Some(seat);
            view.weekly = Some(false);
            view.frequency_change = FrequencyChange::Unchanged;
            view.outcome_input.update(cx, |input, cx| {
                input.set_value("My unsaved draft", window, cx);
            });
            view.editor_open = false;
            view.submit_command(
                super::PendingCommand::Edit(EditRoutineInput {
                    command_id: CommandId::new(),
                    routine,
                    expected_revision: RoutineRevision::FIRST,
                    scheduled_at: Timestamp::now(),
                    definition: draft_definition,
                }),
                cx,
            );
        });
    });
    let gate_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !routine_load_gate
        .0
        .load(std::sync::atomic::Ordering::Acquire)
    {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        assert!(
            std::time::Instant::now() < gate_deadline,
            "routine refresh did not reach the interleaving gate"
        );
    }
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_editor(None, window, cx));
    });
    routine_load_gate.1.notify_one();
    wait_for_routine_view_idle(&executor, window, &view);
    window.update(|window, cx| window.draw(cx).clear(cx));

    let refreshed = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.revision_conflict,
            view.pending_command.is_none(),
            view.editing.as_ref().map(|item| item.revision),
            view.state.rows.first().map(|item| item.revision),
            view.outcome_input.read(cx).value().to_string(),
            view.edit_base_state == super::EditBaseState::Stale,
            view.mutation_error,
            view.mutation_busy,
        )
    });
    assert_eq!(
        refreshed,
        (
            Some(super::RevisionConflictNotice {
                stage: super::RevisionConflictStage::Refreshed,
                edited_routine: Some(routine),
                edit_rebased: true,
            }),
            true,
            None,
            Some(RoutineRevision::FIRST.next().expect("next revision")),
            String::new(),
            false,
            None,
            false,
        )
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.begin_save(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let replaced = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.editing.is_none(),
            view.outcome_input.read(cx).value().to_string(),
            view.conflict_draft.as_ref().map(|draft| draft.editing.id),
            view.pending_author.is_none(),
            view.editor_error,
        )
    });
    assert_eq!(
        replaced,
        (
            true,
            String::new(),
            Some(routine),
            true,
            Some("Review or discard the preserved draft before saving another routine."),
        )
    );
    let stale_pause = window.update(|_, cx| {
        view.read(cx)
            .state
            .rows
            .first()
            .cloned()
            .expect("refreshed routine is present")
    });
    let mut later_revision = stale_pause.clone();
    later_revision.revision = stale_pause.revision.next().expect("third revision");
    later_revision.work.outcome = "Latest concurrent update".to_owned();
    executor
        .block_on(runtime.edit_routine(EditRoutineInput {
            command_id: CommandId::new(),
            routine,
            expected_revision: stale_pause.revision,
            scheduled_at: Timestamp::now(),
            definition: later_revision,
        }))
        .expect("another surface advances the routine again");
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.pause_or_resume(&stale_pause, cx));
    });
    wait_for_routine_view_idle(&executor, window, &view);
    let still_preserved = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.revision_conflict,
            view.conflict_draft
                .as_ref()
                .map(|draft| draft.editing.revision),
            view.conflict_draft
                .as_ref()
                .map(|draft| draft.title.clone()),
            view.editing.is_none(),
        )
    });
    assert_eq!(
        still_preserved,
        (
            Some(super::RevisionConflictNotice {
                stage: super::RevisionConflictStage::Refreshed,
                edited_routine: Some(routine),
                edit_rebased: true,
            }),
            Some(
                RoutineRevision::FIRST
                    .next()
                    .expect("second revision")
                    .next()
                    .expect("third revision")
            ),
            Some("My unsaved draft".to_owned()),
            true,
        )
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.close_editor(window, cx));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.review_conflict_draft(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let restored = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.editor_open,
            view.editing.as_ref().map(|item| item.id),
            view.editing.as_ref().map(|item| item.work.outcome.clone()),
            view.outcome_input.read(cx).value().to_string(),
            view.selected_target,
            view.weekly,
            view.frequency_change,
            view.edit_base_state,
        )
    });
    assert_eq!(
        restored,
        (
            true,
            Some(routine),
            Some("Latest concurrent update".to_owned()),
            "My unsaved draft".to_owned(),
            Some(seat),
            Some(true),
            FrequencyChange::Unchanged,
            super::EditBaseState::Current,
        )
    );
    assert!(window.update(|_, cx| view.read(cx).editor_open));
}

#[test]
fn clock_input_accepts_only_hours_and_minutes_in_range() {
    assert_eq!(parse_clock("09:05"), Some((9, 5)));
    assert_eq!(parse_clock("0:0"), Some((0, 0)));
    assert_eq!(parse_clock("24:00"), None);
    assert_eq!(parse_clock("12:60"), None);
    assert_eq!(parse_clock("noon"), None);
}

#[test]
fn untouched_weekly_edits_preserve_custom_days_and_named_zone() {
    let zone = hull_core::ValidatedZone::parse("America/Los_Angeles")
        .expect("test time zone is available");
    let original = Recurrence::Weekly {
        weekdays: vec![jiff::civil::Weekday::Tuesday],
        at_local: jiff::civil::time(9, 0, 30, 123_456_789),
        zone: zone.clone(),
    };

    assert_eq!(
        editor_frequency_label(Some(true), false, Some(&original)),
        "Tue"
    );
    assert_eq!(recurrence_zone_name(&original), Some("America/Los_Angeles"));
    assert_eq!(
        edited_recurring_recurrence(&original, true, false, 9, 0),
        Some(original.clone())
    );
    assert_eq!(
        edited_recurring_recurrence(&original, true, false, 10, 30),
        Some(Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: jiff::civil::time(10, 30, 0, 0),
            zone,
        })
    );
}

#[test]
fn editing_a_one_off_keeps_its_timestamp_until_its_time_changes() {
    let one_off = Recurrence::OneOff {
        at: Timestamp::now(),
    };
    let time = super::recurrence_time(&one_off);
    let (hour, minute) = parse_clock(&time).expect("formatted one-off time is valid");

    assert_eq!(
        unchanged_one_off(&one_off, hour, minute),
        Some(one_off.clone())
    );
    assert_eq!(unchanged_one_off(&one_off, hour, (minute + 1) % 60), None);
    assert_eq!(
        unchanged_one_off(
            &Recurrence::Daily {
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: hull_core::ValidatedZone::parse("Etc/UTC").unwrap(),
            },
            9,
            0
        ),
        None
    );
}

#[test]
fn declared_result_requires_matching_project_task_and_source_run() {
    let project = hull_core::ProjectId::new();
    let routine = hull_core::RoutineId::new();
    let occurrence = hull_core::OccurrenceId::new();
    let task = hull_core::TaskId::new();
    let obligation = hull_core::QueueItemId::new();
    let run = hull_core::RunId::new();
    let last_run = hull_runtime::RoutineLastRun {
        project,
        routine,
        occurrence,
        task,
        obligation,
        run,
        state: hull_runtime::RoutineLastRunState::Uncertain,
        at: Timestamp::now(),
    };
    let value = |snapshot_project, snapshot_task, completion| {
        super::declared_result_value(
            project,
            routine,
            last_run,
            snapshot_project,
            snapshot_task,
            completion,
        )
    };

    assert_eq!(
        value(project, task, Some(("saved", obligation, run))),
        super::DeclaredResultValue::Text("saved".to_owned())
    );
    assert_eq!(
        value(project, task, None),
        super::DeclaredResultValue::NoDeclaration
    );
    assert_eq!(
        value(
            project,
            task,
            Some(("newer", hull_core::QueueItemId::new(), run))
        ),
        super::DeclaredResultValue::DifferentSource
    );
    assert_eq!(
        value(
            project,
            task,
            Some(("newer run", obligation, hull_core::RunId::new()))
        ),
        super::DeclaredResultValue::DifferentSource
    );
    assert_eq!(
        value(hull_core::ProjectId::new(), task, None),
        super::DeclaredResultValue::BindingMismatch
    );
    assert_eq!(
        super::declared_result_value(
            project,
            hull_core::RoutineId::new(),
            last_run,
            project,
            task,
            None,
        ),
        super::DeclaredResultValue::BindingMismatch
    );
    assert_eq!(
        value(project, hull_core::TaskId::new(), None),
        super::DeclaredResultValue::BindingMismatch
    );
    assert_eq!(
        value(
            project,
            task,
            Some((
                "x".repeat(super::MAX_DECLARED_RESULT_CHARS + 1).as_str(),
                obligation,
                run
            ))
        ),
        super::DeclaredResultValue::Text(format!(
            "{}…",
            "x".repeat(super::MAX_DECLARED_RESULT_CHARS)
        ))
    );
}

#[test]
fn pending_command_cannot_be_replaced_but_can_be_retried() {
    use hull_core::CommandId;

    let active = CommandId::new();
    let other = CommandId::new();
    assert!(!command_submission_allowed(
        false,
        false,
        Some(active),
        other
    ));
    assert!(command_submission_allowed(
        false,
        false,
        Some(active),
        active
    ));
    assert!(!command_submission_allowed(
        true,
        false,
        Some(active),
        active
    ));
    assert!(!command_submission_allowed(false, true, None, other));
}
