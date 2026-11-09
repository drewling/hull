use hull_core::ViewAvailability;
use hull_runtime::{ActiveWorkSeatFreshness, ProjectActiveWorkSnapshot};

pub(super) fn active_work_seat_snapshot_is_current(
    candidate: &ViewAvailability<ActiveWorkSeatFreshness>,
    latest: Option<ActiveWorkSeatFreshness>,
) -> bool {
    match candidate {
        ViewAvailability::Available(candidate) => {
            latest.is_none_or(|latest| candidate.cursor >= latest.cursor)
        }
        ViewAvailability::Unknown
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported => latest.is_none(),
    }
}

pub(super) fn active_work_seat_freshness(
    availability: &ViewAvailability<ActiveWorkSeatFreshness>,
) -> Option<ActiveWorkSeatFreshness> {
    match availability {
        ViewAvailability::Available(freshness) => Some(*freshness),
        ViewAvailability::Unknown
        | ViewAvailability::Unavailable
        | ViewAvailability::Unsupported => None,
    }
}

pub(super) fn carry_active_work_seat_facts(
    incoming: &mut ProjectActiveWorkSnapshot,
    current: &ProjectActiveWorkSnapshot,
) {
    copy_active_work_seat_facts(incoming, current);
}

pub(super) fn update_active_work_seat_facts(
    current: &mut ProjectActiveWorkSnapshot,
    incoming: &ProjectActiveWorkSnapshot,
) {
    copy_active_work_seat_facts(current, incoming);
}

fn copy_active_work_seat_facts(
    target: &mut ProjectActiveWorkSnapshot,
    source: &ProjectActiveWorkSnapshot,
) {
    for item in &mut target.items {
        let source_item = source
            .items
            .iter()
            .find(|source_item| source_item.task == item.task);
        item.observed_active_seat_ids = source_item.map_or(ViewAvailability::Unknown, |source| {
            source.observed_active_seat_ids.clone()
        });
        item.observed_active_seat_ids_coverage = source_item
            .map_or(ViewAvailability::Unknown, |source| {
                source.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = source_item.map_or(ViewAvailability::Unknown, |source| {
            source.recorded_running_seat_ids.clone()
        });
        item.recorded_running_seat_ids_coverage = source_item
            .map_or(ViewAvailability::Unknown, |source| {
                source.recorded_running_seat_ids_coverage.clone()
            });
    }
    target.seat_snapshot = source.seat_snapshot.clone();
}
