use super::format_own_routines;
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
            },
            RoutineListItem {
                definition: other,
                deleted_at: None,
                last_run: None,
            },
            RoutineListItem {
                definition: deleted,
                deleted_at: Some(Timestamp::now()),
                last_run: None,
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

fn routine_definition(project: ProjectId, target: SeatId) -> RoutineDefinition {
    RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        target,
        work: PinnedRoutineWork {
            outcome: "Review support tickets".into(),
            done_condition: "The requested review is complete".into(),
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
    }
}
