use super::{CreateRoutineArguments, format_own_routines, recurrence};
use hull_core::{
    MissedRunPolicy, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Scope, SeatId, Timestamp, ValidatedZone,
};
use hull_core::{RoutineListItem, RoutineListPage};

#[test]
fn own_routine_listing_excludes_other_seats_and_deleted_records() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_seat = SeatId::new();
    let mut own = routine_definition(project, seat);
    own.work.outcome = "My daily review".into();
    let mut other = routine_definition(project, other_seat);
    other.work.outcome = "Another seat's routine".into();
    let mut deleted = routine_definition(project, seat);
    deleted.work.outcome = "Deleted routine".into();
    let item = |definition, deleted_at| RoutineListItem {
        definition,
        deleted_at,
        last_run: None,
        run_now_busy: false,
        has_scheduled_occurrence: false,
    };
    let page = RoutineListPage {
        routines: vec![
            item(own, None),
            item(other, None),
            item(deleted, Some(Timestamp::now())),
        ],
        next_offset: Some(25),
    };

    let listing = format_own_routines(page, seat);

    assert!(listing.contains("My daily review"));
    assert!(!listing.contains("Another seat's routine"));
    assert!(!listing.contains("Deleted routine"));
    assert!(listing.contains("Continue with offset 25"));
}

#[test]
fn a_relative_one_off_crosses_the_minute_without_rounding() {
    let now = Timestamp::from_utc("2026-12-13T23:59:49Z".parse().unwrap()).unwrap();
    let at = Timestamp::from_utc("2026-12-14T00:00:49Z".parse().unwrap()).unwrap();
    assert_eq!(super::first_run(None, Some(60), now), Some(at));
    assert_eq!(super::first_run(Some(at), None, now), Some(at));
    assert!(super::first_run(Some(at), Some(60), now).is_none());
    for delay in [None, Some(0), Some(-1), Some(i64::MAX)] {
        assert!(super::first_run(None, delay, now).is_none());
    }
}

#[test]
fn routine_schedule_rejects_an_invalid_time() {
    let arguments = CreateRoutineArguments {
        title: "Review".into(),
        instruction: "Review the result".into(),
        target: Some(SeatId::new().to_string()),
        schedule_kind: "daily".into(),
        at: None,
        delay_seconds: None,
        time: Some("25:00".into()),
        timezone: Some("America/Chicago".into()),
        weekdays: None,
        day_of_month: None,
        every: None,
        minutes: None,
        hours: None,
        runs: None,
        until: None,
        report_requested: false,
    };
    assert!(recurrence(&arguments).is_none());
}

fn routine_definition(project: ProjectId, target: SeatId) -> RoutineDefinition {
    RoutineDefinition {
        runs_started: 0,
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::of_project(project),
        target,
        work: PinnedRoutineWork {
            outcome: "Review support tickets".into(),
            done_condition: Some("The requested review is complete".into()),
            instruction: "Review the open support tickets".into(),
        },
        recurrence: Recurrence::Daily {
            repeat: Default::default(),
            at_local: "09:30".parse().unwrap(),
            zone: ValidatedZone::parse("America/Chicago").unwrap(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
        report_requested: false,
    }
}

#[test]
fn any_repeat_accepts_at_most_one_limit() {
    let mut arguments:CreateRoutineArguments=serde_json::from_value(serde_json::json!({"title":"Check", "instruction":"Check the build", "schedule_kind":"interval", "hours":2,"runs":10})).unwrap();
    assert!(matches!(
        recurrence(&arguments),
        Some(Recurrence::Interval {
            minutes: 120,
            limit: hull_core::IntervalLimit::Runs(10),
            ..
        })
    ));
    arguments.time = Some("09:00".into());
    assert!(recurrence(&arguments).is_none());
    arguments.time = None;
    arguments.until = Timestamp::from_utc("2099-01-01T00:00:00Z".parse().unwrap());
    assert!(recurrence(&arguments).is_none());
    arguments.runs = None;
    assert!(matches!(
        recurrence(&arguments),
        Some(Recurrence::Interval {
            limit: hull_core::IntervalLimit::Until(_),
            ..
        })
    ));
    arguments.until = None;
    assert_eq!(
        recurrence(&arguments).unwrap().limit(),
        hull_core::IntervalLimit::Never
    );
    arguments.hours = None;
    arguments.minutes = Some(15);
    arguments.runs = Some(8);
    assert!(matches!(
        recurrence(&arguments),
        Some(Recurrence::Interval {
            minutes: 15,
            limit: hull_core::IntervalLimit::Runs(8),
            ..
        })
    ));
    arguments.minutes = None;
    arguments.schedule_kind = "weekly".into();
    arguments.weekdays = Some(vec![1]);
    arguments.time = Some("09:00".into());
    arguments.timezone = Some("UTC".into());
    arguments.every = Some(2);
    assert_eq!(recurrence(&arguments).unwrap().calendar().unwrap().every, 2);
}
