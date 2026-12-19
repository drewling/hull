use super::{CreateRoutineArguments, created_routine, format_own_routines, recurrence};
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
    let page = RoutineListPage {
        routines: vec![
            RoutineListItem {
                definition: own,
                deleted_at: None,
                last_run: None,
                has_active_manual_run: false,
                has_scheduled_occurrence: false,
            },
            RoutineListItem {
                definition: other,
                deleted_at: None,
                last_run: None,
                has_active_manual_run: false,
                has_scheduled_occurrence: false,
            },
            RoutineListItem {
                definition: deleted,
                deleted_at: Some(Timestamp::now()),
                last_run: None,
                has_active_manual_run: false,
                has_scheduled_occurrence: false,
            },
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
    assert_eq!(
        super::one_off(None, Some(60), now),
        Some(Recurrence::OneOff { at })
    );
    assert_eq!(
        super::one_off(Some(at), None, now),
        Some(Recurrence::OneOff { at })
    );
    assert!(super::one_off(Some(at), Some(60), now).is_none());
    for delay in [None, Some(0), Some(-1), Some(i64::MAX)] {
        assert!(super::one_off(None, delay, now).is_none());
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
        report_requested: false,
    };
    assert!(recurrence(&arguments).is_none());
}

#[test]
fn saved_routine_confirmation_uses_the_committed_definition() {
    let project = ProjectId::new();
    let target = SeatId::new();
    let mut definition = routine_definition(project, target);
    definition.next_due = Some(hull_core::NextDue {
        nominal: hull_core::NominalScheduledOccurrenceKey::OneOff {
            routine: definition.id,
            revision: definition.revision,
            at: Timestamp::from_utc("2026-12-14T00:00:49Z".parse().unwrap()).unwrap(),
        },
        resolved_at: Some(Timestamp::from_utc("2026-12-14T00:00:49Z".parse().unwrap()).unwrap()),
    });

    let outcome = created_routine(definition);

    assert!(format!("{outcome:?}").contains(&target.to_string()));
}

fn routine_definition(project: ProjectId, target: SeatId) -> RoutineDefinition {
    RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        target,
        work: PinnedRoutineWork {
            outcome: "Review support tickets".into(),
            done_condition: Some("The requested review is complete".into()),
            instruction: "Review the open support tickets".into(),
        },
        recurrence: Recurrence::Daily {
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
