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
    for item in &mut incoming.items {
        let current_item = current
            .items
            .iter()
            .find(|current_item| current_item.task == item.task);
        item.observed_active_seat_ids = current_item.map_or(ViewAvailability::Unknown, |current| {
            current.observed_active_seat_ids.clone()
        });
        item.observed_active_seat_ids_coverage = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.recorded_running_seat_ids.clone()
            });
        item.recorded_running_seat_ids_coverage = current_item
            .map_or(ViewAvailability::Unknown, |current| {
                current.recorded_running_seat_ids_coverage.clone()
            });
    }
    incoming.seat_snapshot = current.seat_snapshot.clone();
}

pub(super) fn update_active_work_seat_facts(
    current: &mut ProjectActiveWorkSnapshot,
    incoming: &ProjectActiveWorkSnapshot,
) {
    for item in &mut current.items {
        let incoming_item = incoming
            .items
            .iter()
            .find(|incoming_item| incoming_item.task == item.task);
        item.observed_active_seat_ids = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.observed_active_seat_ids.clone()
            });
        item.observed_active_seat_ids_coverage = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.recorded_running_seat_ids.clone()
            });
        item.recorded_running_seat_ids_coverage = incoming_item
            .map_or(ViewAvailability::Unknown, |incoming| {
                incoming.recorded_running_seat_ids_coverage.clone()
            });
    }
    current.seat_snapshot = incoming.seat_snapshot.clone();
}
