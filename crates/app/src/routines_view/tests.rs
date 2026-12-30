use super::{one_off_schedule, run_now_blocked_reason};
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Scope, SeatId, Timestamp,
};

async fn wait_for_routine_view_idle(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
) {
    crate::notification_test_support::wait_for_view(
        window,
        view,
        std::time::Duration::from_secs(5),
        |view, _| !view.state.loading && !view.mutation_busy,
    )
    .await;
}

async fn wait_for_routine_rows(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
    expected_rows: usize,
    timeout: std::time::Duration,
) {
    crate::notification_test_support::wait_for_view(window, view, timeout, |view, _| {
        view.state.rows.len() == expected_rows && !view.state.loading
    })
    .await;
}

#[gpui::test]
async fn submitted_routine_create_stays_in_its_original_project(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use hull_core::{
        CreateRoutineInput, MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition,
        RoutineId, RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use hull_runtime::{Runtime, RuntimeChange};
    use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let other = ProjectId::new();
    let seat = SeatId::new();
    let routine = RoutineId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    executor.block_on(async {
        for (id, name) in [(project, "Original"), (other, "Other")] {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            runtime
                .create_project(id, name.into(), folder)
                .await
                .unwrap();
        }
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
    });
    let original = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Original",
    );
    let other_data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        other,
        "Other",
    );
    let seats = HashMap::from([(seat, ("Worker".into(), None))]);
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (data, seat_names) = (original.clone(), seats.clone());
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| super::RoutinesView::new(data, seat_names, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    wait_for_routine_view_idle(window, &view).await;
    let mut changes = runtime.subscribe_changes();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.submit_command(
                super::PendingCommand::Create(CreateRoutineInput {
                    scheduled_at: Timestamp::now(),
                    definition: RoutineDefinition {
                        id: routine,
                        revision: RoutineRevision::FIRST,
                        scope: Scope::of_project(project),
                        target: seat,
                        work: PinnedRoutineWork {
                            outcome: "Daily review".into(),
                            done_condition: Some("Done".into()),
                            instruction: "Review the work".into(),
                        },
                        recurrence: Recurrence::Daily {
                            repeat: hull_core::CalendarRepeat::default(),
                            at_local: jiff::civil::time(9, 0, 0, 0),
                            zone: ValidatedZone::parse("Etc/UTC").unwrap(),
                        },
                        enabled: true,
                        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                        runs_started: 0,
                        paused_ranges: Vec::new(),
                        next_due: None,
                        report_requested: false,
                    },
                }),
                cx,
            );
            assert!(view.mutation_busy && view.editor_open);
            // Switch before yielding to the submitted command's detached task.
            view.set_target(other_data, Some(HashMap::new()), window, cx);
            assert!(!view.editor_open);
        });
    });
    executor.spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(changes.recv().await.unwrap(), RuntimeChange::Data { project: Some(id), .. } if id == project)
                    && runtime.routine(project, routine).await.unwrap().is_some()
                {
                    break;
                }
            }
        }).await.expect("submitted routine committed in the original project");
        assert!(runtime.list_routines(other, 0, 10).await.unwrap().routines.is_empty());
    }).await.unwrap();
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.state.rows.is_empty());
            assert!(!view.editor_open);
            view.set_target(original, Some(seats), window, cx);
        });
    });
    wait_for_routine_rows(window, &view, 1, Duration::from_secs(5)).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.rows[0].id, routine);
        assert!(!view.editor_open);
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().all(|item| item.label() != Some("Retry")),
    )
    .await;
}

#[test]
fn run_now_is_blocked_while_a_routine_change_or_manual_run_is_pending() {
    assert_eq!(run_now_blocked_reason(false, false), None);
    assert!(run_now_blocked_reason(true, false).is_some());
    assert_eq!(
        run_now_blocked_reason(false, true),
        Some("This routine is already queued or running.")
    );
}

#[test]
fn one_off_schedule_rejects_dst_gaps_and_uses_the_earlier_fold() {
    let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
    let time = jiff::civil::time(2, 30, 0, 0);
    assert!(one_off_schedule(None, jiff::civil::date(2027, 3, 14), time, &zone).is_err());
    assert_eq!(
        one_off_schedule(
            None,
            jiff::civil::date(2027, 11, 7),
            jiff::civil::time(1, 30, 0, 0),
            &zone
        ),
        Ok(Recurrence::OneOff {
            at: Timestamp::from_utc("2027-11-07T05:30:00Z".parse().unwrap()).unwrap(),
        })
    );
}

#[test]
fn one_off_next_label_distinguishes_a_scheduled_occurrence_from_an_expired_deadline() {
    let definition = one_off_review();
    assert_eq!(super::presentation::next_run_label(&definition, true), "—");
    assert_eq!(
        super::presentation::next_run_label(&definition, false),
        "Expired"
    );
}

fn one_off_review() -> RoutineDefinition {
    let project = ProjectId::new();
    let routine = RoutineId::new();
    RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope: Scope::of_project(project),
        target: SeatId::new(),
        work: PinnedRoutineWork {
            outcome: "One-time review".into(),
            done_condition: Some("Done".into()),
            instruction: "Review".into(),
        },
        recurrence: hull_core::Recurrence::OneOff {
            at: Timestamp::from_utc(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(48))
                .unwrap(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        runs_started: 0,
        paused_ranges: Vec::new(),
        next_due: None,
        report_requested: false,
    }
}

#[test]
fn interval_editor_preserves_instants_and_rejects_erasing_started_runs() {
    use super::{
        IntervalDraft, local_date,
        presentation::{recurrence_label, status_label},
    };
    use hull_core::{IntervalLimit, NextDue, NominalScheduledOccurrenceKey};
    let first = Timestamp::from_utc("2027-01-02T11:00:45Z".parse().unwrap()).unwrap();
    let local = first
        .as_utc()
        .to_zoned_datetime(jiff::tz::TimeZone::system());
    let time = jiff::civil::time(local.hour(), local.minute(), 0, 0);
    let mut routine = one_off_review();
    routine.recurrence = Recurrence::Interval {
        first,
        minutes: 120,
        limit: IntervalLimit::Runs(10),
    };
    routine.next_due = Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff {
            routine: routine.id,
            revision: routine.revision,
            at: first,
        },
        resolved_at: Some(first),
    });
    routine.runs_started = 3;
    assert_eq!(recurrence_label(&routine.recurrence), "Every 2 hours");
    assert_eq!(status_label(&routine), "Active · 3 of 10 runs");
    let draft = |limit| {
        IntervalDraft::from_schedule(Some(&Recurrence::Interval {
            first,
            minutes: 120,
            limit,
        }))
    };
    assert!(
        draft(IntervalLimit::Runs(2))
            .schedule(Some(&routine), local_date(first), time)
            .is_err()
    );
    assert_eq!(
        draft(IntervalLimit::Runs(10))
            .schedule(Some(&routine), local_date(first), time)
            .unwrap(),
        routine.recurrence
    );
    routine.runs_started = 10;
    routine.enabled = false;
    routine.next_due = None;
    assert_eq!(status_label(&routine), "Finished · 10 of 10 runs");
    routine.recurrence = Recurrence::Interval {
        first,
        minutes: 60,
        limit: IntervalLimit::Until(first),
    };
    assert_eq!(
        IntervalDraft::from_schedule(Some(&routine.recurrence))
            .schedule(Some(&routine), local_date(first), time)
            .unwrap(),
        routine.recurrence
    );
}

#[test]
fn repeat_editor_keeps_calendar_phase_and_preview_when_changing_ends() {
    use super::{IntervalDraft, picker_date, presentation::schedule_summary};
    use hull_core::{CalendarRepeat, IntervalLimit, ValidatedZone};
    use jiff::civil::{Weekday, date, time};
    let at = |s: &str| Timestamp::from_utc(s.parse().unwrap()).unwrap();
    let now = at("2027-02-01T00:00:00Z");
    let mut routine = one_off_review();
    let repeat = CalendarRepeat {
        every: 2,
        anchor: date(2027, 1, 31),
        limit: IntervalLimit::Never,
    };
    let zone = ValidatedZone::parse("America/New_York").unwrap();
    let at_local = time(9, 0, 0, 0);
    routine.runs_started = 3;
    for schedule in [
        Recurrence::Daily {
            repeat,
            zone: zone.clone(),
            at_local,
        },
        Recurrence::Weekly {
            repeat,
            weekdays: vec![Weekday::Monday, Weekday::Friday],
            zone: zone.clone(),
            at_local,
        },
        Recurrence::Monthly {
            repeat,
            day_of_month: 31,
            zone,
            at_local,
        },
    ] {
        routine.recurrence = schedule.clone();
        for limit in [
            IntervalLimit::Runs(3),
            IntervalLimit::Runs(6),
            IntervalLimit::Until(at("2027-03-31T13:00:00Z")),
        ] {
            let mut edited = schedule.clone();
            edited.set_limit(limit);
            let draft = IntervalDraft::from_schedule(Some(&edited));
            let actual = draft
                .schedule(Some(&routine), picker_date(repeat.anchor), at_local)
                .unwrap();
            assert_eq!(actual, edited);
            let summary = schedule_summary(&actual, Some(&routine), now);
            assert_eq!(
                summary.contains("No runs left"),
                limit == IntervalLimit::Runs(3)
            );
            if matches!(actual, Recurrence::Monthly { .. }) && limit == IntervalLimit::Runs(6) {
                assert!(
                    summary.contains("Next run Wed, Mar 31 at 9:00 AM"),
                    "{summary}"
                );
            }
        }
    }
}

#[test]
fn monthly_editor_rejects_a_phase_that_never_reaches_the_selected_day() {
    let anchor = jiff::civil::date(2027, 2, 1);
    let time = jiff::civil::time(9, 0, 0, 0);
    for every in [1, 12] {
        let schedule = Recurrence::Monthly {
            repeat: hull_core::CalendarRepeat {
                anchor,
                every,
                limit: hull_core::IntervalLimit::Never,
            },
            day_of_month: 31,
            at_local: time,
            zone: hull_core::ValidatedZone::parse("UTC").unwrap(),
        };
        let draft = super::IntervalDraft::from_schedule(Some(&schedule));
        assert_eq!(
            draft
                .schedule(None, super::picker_date(anchor), time)
                .is_ok(),
            every == 1
        );
    }
}
