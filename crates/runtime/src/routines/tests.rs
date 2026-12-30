use super::*;
use hull_core::{
    MissedRunPolicy, PausedRange, PinnedRoutineWork, Recurrence, RoutineRevision, Scope, SeatId,
    ValidatedZone,
};

fn at(text: &str) -> Timestamp {
    Timestamp::from_utc(text.parse().unwrap()).unwrap()
}

fn daily_at_nine_utc(paused_ranges: Vec<PausedRange>) -> RoutineDefinition {
    let mut definition = RoutineDefinition {
        runs_started: 0,
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::of_project(ProjectId::new()),
        target: SeatId::new(),
        work: PinnedRoutineWork {
            outcome: "Review".into(),
            done_condition: Some("Reviewed".into()),
            instruction: "Review the work".into(),
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("UTC").unwrap(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges,
        next_due: None,
        report_requested: false,
    };
    definition.next_due =
        crate::routine_scheduler::next_due(&definition, at("2026-01-01T00:00:00Z"));
    definition
}

fn prepare(definition: &RoutineDefinition, now: Timestamp) -> AdmitScheduledOccurrenceInput {
    prepare_scheduled_input(definition, now).unwrap()
}

fn scheduled_for(input: &AdmitScheduledOccurrenceInput) -> Option<Timestamp> {
    input
        .occurrence
        .as_ref()
        .map(|occurrence| match occurrence.timing {
            OccurrenceTiming::Scheduled {
                resolution: OccurrenceResolution::Resolved { scheduled_for, .. },
            } => scheduled_for,
            _ => panic!("a started run has a resolved time"),
        })
}

#[test]
fn reopening_after_missed_days_starts_only_the_latest_time_within_a_day() {
    let definition = daily_at_nine_utc(Vec::new());
    let now = at("2026-01-05T10:00:00Z");

    let input = prepare(&definition, now);

    assert_eq!(scheduled_for(&input), Some(at("2026-01-05T09:00:00Z")));
    assert_eq!(
        input.following_due.unwrap().resolved_at,
        Some(at("2026-01-06T09:00:00Z"))
    );
}

#[test]
fn times_older_than_a_day_or_inside_a_pause_only_advance_the_schedule() {
    let mut one_off = daily_at_nine_utc(Vec::new());
    one_off.recurrence = Recurrence::OneOff {
        at: at("2026-01-01T09:00:00Z"),
    };
    one_off.next_due = crate::routine_scheduler::next_due(&one_off, at("2026-01-01T00:00:00Z"));
    let input = prepare(&one_off, at("2026-01-03T09:00:00Z"));
    assert!(input.occurrence.is_none());
    assert!(input.following_due.is_none());

    let paused = daily_at_nine_utc(vec![PausedRange {
        paused_at: at("2026-01-04T08:00:00Z"),
        resumed_at: Some(at("2026-01-04T10:00:00Z")),
    }]);
    let input = prepare(&paused, at("2026-01-04T11:00:00Z"));
    assert!(input.occurrence.is_none());
    assert_eq!(
        input.following_due.unwrap().resolved_at,
        Some(at("2026-01-05T09:00:00Z"))
    );
}

#[test]
fn delayed_one_off_waits_until_its_due_time() {
    let due = at("2026-01-01T09:05:00Z");
    let mut definition = daily_at_nine_utc(Vec::new());
    definition.recurrence = Recurrence::OneOff { at: due };
    definition.next_due =
        crate::routine_scheduler::next_due(&definition, at("2026-01-01T09:00:00Z"));

    assert!(prepare_scheduled_input(&definition, at("2026-01-01T09:04:59Z")).is_none());

    let input = prepare_scheduled_input(&definition, due).unwrap();
    assert_eq!(scheduled_for(&input), Some(due));
}

#[test]
fn interval_coalesces_missed_slots_and_includes_the_exact_deadline() {
    let mut definition = daily_at_nine_utc(Vec::new());
    let first = at("2026-01-01T09:00:00Z");
    let end = at("2026-01-01T15:00:00Z");
    definition.recurrence = Recurrence::Interval {
        first,
        hours: 2,
        limit: hull_core::IntervalLimit::Until(end),
    };
    definition.next_due = crate::routine_scheduler::next_due(&definition, first);
    let missed = prepare(&definition, at("2026-01-01T14:30:00Z"));
    assert_eq!(scheduled_for(&missed), Some(at("2026-01-01T13:00:00Z")));
    definition.next_due = missed.following_due;
    let final_run = prepare(&definition, end);
    assert_eq!(scheduled_for(&final_run), Some(end));
    assert!(final_run.following_due.is_none());
}
