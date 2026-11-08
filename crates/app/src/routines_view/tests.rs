use super::presentation::{
    editor_frequency_label, local_zone_label, one_off_last_run_display, recurrence_zone_name,
};
use super::{
    EditorKeyAction, FrequencyChange, RoutinePagingState, append_zone_label,
    command_submission_allowed, edited_recurring_recurrence, last_run_display, parse_clock,
    run_now_blocked_reason, short_zone_label, unchanged_one_off,
};
use chrono::{DateTime, FixedOffset};
use gpui::{AppContext as _, FocusHandle, Focusable as _, IntoElement, Render, div, prelude::*};
use gpui_component::input::{Textarea, TextareaState};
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
    reason = "Covers the real paged Runtime load after the initial preview task has completed."
)]
fn later_routine_page_loads_previews_after_the_initial_preview_task_finishes(
    test_cx: &mut gpui::TestAppContext,
) {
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

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        let initial_previews_finished = window.update(|_, cx| {
            let view = view.read(cx);
            view.state.rows.len() == crate::shell::runtime_data::routines::ROUTINE_PAGE_SIZE
                && view.preview_task.is_none()
                && view
                    .state
                    .rows
                    .iter()
                    .all(|routine| view.state.previews.contains_key(&routine.id))
        });
        if initial_previews_finished {
            break;
        }
        let status = window.update(|_, cx| {
            let view = view.read(cx);
            format!(
                "rows={}, previews={}, preview_task={}, loading={}, paging={:?}, error={}",
                view.state.rows.len(),
                view.state.previews.len(),
                view.preview_task.is_some(),
                view.state.loading,
                view.state.paging_state,
                view.state.error,
            )
        });
        assert!(
            std::time::Instant::now() < deadline,
            "initial routine page previews did not finish: {status}"
        );
    }

    window.update(|_, cx| {
        view.update(cx, super::RoutinesView::load_more_routines);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        executor.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        });
        window.run_until_parked();
        let later_page_previews_finished = window.update(|_, cx| {
            let view = view.read(cx);
            view.state.rows.len() == crate::shell::runtime_data::routines::ROUTINE_PAGE_SIZE + 1
                && view.state.paging_state == RoutinePagingState::Idle
                && view.preview_task.is_none()
                && view
                    .state
                    .rows
                    .iter()
                    .all(|routine| view.state.previews.contains_key(&routine.id))
        });
        if later_page_previews_finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "later routine page preview did not finish"
        );
    }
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

struct FocusHarness {
    group: FocusHandle,
    name: FocusHandle,
    instruction: gpui::Entity<TextareaState>,
    instruction_focus: FocusHandle,
    frequency: FocusHandle,
    time: FocusHandle,
    seat: FocusHandle,
    cancel: FocusHandle,
    save: FocusHandle,
    handled_tabs: usize,
}

impl Render for FocusHarness {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let control = |label: &'static str, focus: &FocusHandle| {
            div().track_focus(focus).tab_stop(true).child(label)
        };
        div()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let action = super::editor_key_action(
                    event.keystroke.key.as_str(),
                    event.keystroke.modifiers.shift,
                    event.keystroke.modifiers.control
                        || event.keystroke.modifiers.alt
                        || event.keystroke.modifiers.platform
                        || event.keystroke.modifiers.function,
                );
                match action {
                    EditorKeyAction::Next | EditorKeyAction::Previous => {
                        this.handled_tabs += 1;
                        crate::focus_trap::cycle_focus_within(
                            &this.group,
                            &this.name,
                            action == EditorKeyAction::Previous,
                            window,
                            cx,
                        );
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    EditorKeyAction::Close | EditorKeyAction::Unhandled => {}
                }
            }))
            .child(
                div()
                    .key_context("RoutineEditor")
                    .track_focus(&self.group)
                    .tab_group()
                    .tab_stop(false)
                    .child(control("Name", &self.name))
                    .child(Textarea::new(&self.instruction).h(gpui::px(80.)))
                    .child(control("Frequency", &self.frequency))
                    .child(control("Time", &self.time))
                    .child(control("Seat", &self.seat))
                    .child(control("Cancel", &self.cancel))
                    .child(control("Save", &self.save)),
            )
    }
}

fn routine_editor_focus_stops(harness: &FocusHarness) -> [(&'static str, FocusHandle); 7] {
    [
        ("Name", harness.name.clone()),
        ("Instruction", harness.instruction_focus.clone()),
        ("Frequency", harness.frequency.clone()),
        ("Time", harness.time.clone()),
        ("Seat", harness.seat.clone()),
        ("Cancel", harness.cancel.clone()),
        ("Save", harness.save.clone()),
    ]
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
fn schedule_labels_always_identify_their_time_zone() {
    assert_eq!(
        append_zone_label("Daily 9:00 AM", "America/Los_Angeles"),
        "Daily 9:00 AM PT"
    );
    assert_eq!(short_zone_label("America/Los_Angeles"), "PT");
    assert_eq!(short_zone_label("America/New_York"), "ET");
}

#[test]
fn local_zone_labels_use_the_offset_when_the_zone_name_is_unavailable() {
    assert_eq!(local_zone_label(None, -21_600), "UTC-6");
    assert_eq!(local_zone_label(None, 19_800), "UTC+5:30");
    assert_eq!(local_zone_label(Some("Australia/Sydney"), 36_000), "UTC+10");
    assert_eq!(local_zone_label(Some("America/Chicago"), -18_000), "CT");
}

#[gpui::test]
fn routine_editor_tab_moves_out_of_instruction_and_wraps_within_dialog(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.bind_keys(super::editor_tab_bindings()));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let instruction =
            cx.new(|cx| TextareaState::new(window, cx).default_value("Work instruction"));
        let instruction_focus = instruction.read(cx).focus_handle(cx);
        instruction.update(cx, |state, cx| state.focus(window, cx));
        FocusHarness {
            group: cx.focus_handle(),
            name: cx.focus_handle().tab_stop(true),
            instruction,
            instruction_focus,
            frequency: cx.focus_handle().tab_stop(true),
            time: cx.focus_handle().tab_stop(true),
            seat: cx.focus_handle().tab_stop(true),
            cancel: cx.focus_handle().tab_stop(true),
            save: cx.focus_handle().tab_stop(true),
            handled_tabs: 0,
        }
    });
    let stops = window.update(|_, cx| {
        let harness = harness.read(cx);
        routine_editor_focus_stops(harness)
    });
    crate::focus_test_support::assert_tab_cycle(window, &stops, 1);
    window.update(|_, cx| {
        assert_eq!(harness.read(cx).handled_tabs, 14);
        let instruction = harness.read(cx).instruction.clone();
        assert_eq!(instruction.read(cx).value(), "Work instruction");
    });
}

#[test]
fn last_run_uses_local_day_and_keeps_full_timestamp_for_tooltip() {
    use hull_runtime::{RoutineLastRun, RoutineLastRunState};

    let time_zone = FixedOffset::east_opt(2 * 60 * 60).expect("valid offset");
    let now = Timestamp::from_utc(
        DateTime::parse_from_rfc3339("2026-10-25T00:30:00Z")
            .expect("valid current timestamp")
            .to_utc(),
    );
    assert_eq!(
        last_run_display(None, now, &time_zone),
        ("Not run yet".to_owned(), None)
    );
    let run_identity = hull_runtime::RoutineLastRun {
        project: hull_core::ProjectId::new(),
        routine: hull_core::RoutineId::new(),
        occurrence: hull_core::OccurrenceId::new(),
        task: hull_core::TaskId::new(),
        obligation: hull_core::QueueItemId::new(),
        run: hull_core::RunId::new(),
        state: RoutineLastRunState::Failed,
        at: now,
    };
    let (failed, tooltip) = last_run_display(
        Some(RoutineLastRun {
            at: Timestamp::from_utc(
                DateTime::parse_from_rfc3339("2026-10-24T23:15:00Z")
                    .expect("valid last-run timestamp")
                    .to_utc(),
            ),
            ..run_identity
        }),
        now,
        &time_zone,
    );
    assert_eq!(failed, "Failed · 1:15 AM");
    assert_eq!(
        tooltip.as_deref(),
        Some("Failed · October 25, 2026 at 1:15:00 AM +02:00")
    );

    let (older, _) = last_run_display(
        Some(RoutineLastRun {
            state: RoutineLastRunState::Ok,
            at: Timestamp::from_utc(
                DateTime::parse_from_rfc3339("2026-10-23T23:15:00Z")
                    .expect("valid older timestamp")
                    .to_utc(),
            ),
            ..run_identity
        }),
        now,
        &time_zone,
    );
    assert_eq!(older, "Succeeded · Oct 24");
    let (one_off, tooltip) = one_off_last_run_display(
        Some(RoutineLastRun {
            state: RoutineLastRunState::Ok,
            at: Timestamp::from_utc(
                DateTime::parse_from_rfc3339("2026-10-23T23:15:00Z")
                    .expect("valid one-off timestamp")
                    .to_utc(),
            ),
            ..run_identity
        }),
        now,
        &time_zone,
    );
    assert_eq!(one_off, "Ran Oct 24");
    assert_eq!(
        tooltip.as_deref(),
        Some("Succeeded · October 24, 2026 at 1:15:00 AM +02:00")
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
