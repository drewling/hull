use hull_core::ViewError;
use hull_runtime::{ActiveWorkSeatFreshness, ProjectActiveWorkSnapshot};

pub(super) fn active_work_seat_snapshot_is_current(
    candidate: &Result<ActiveWorkSeatFreshness, ViewError>,
    latest: Option<ActiveWorkSeatFreshness>,
) -> bool {
    match candidate {
        Ok(candidate) => latest.is_none_or(|latest| candidate.cursor >= latest.cursor),
        Err(ViewError::Unknown) | Err(ViewError::Unavailable) | Err(ViewError::Unsupported) => {
            latest.is_none()
        }
    }
}

pub(super) fn active_work_seat_freshness(
    availability: &Result<ActiveWorkSeatFreshness, ViewError>,
) -> Option<ActiveWorkSeatFreshness> {
    match availability {
        Ok(freshness) => Some(*freshness),
        Err(ViewError::Unknown) | Err(ViewError::Unavailable) | Err(ViewError::Unsupported) => None,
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
        item.observed_active_seat_ids = source_item.map_or(Err(ViewError::Unknown), |source| {
            source.observed_active_seat_ids.clone()
        });
        item.observed_active_seat_ids_coverage = source_item
            .map_or(Err(ViewError::Unknown), |source| {
                source.observed_active_seat_ids_coverage.clone()
            });
        item.recorded_running_seat_ids = source_item.map_or(Err(ViewError::Unknown), |source| {
            source.recorded_running_seat_ids.clone()
        });
        item.recorded_running_seat_ids_coverage = source_item
            .map_or(Err(ViewError::Unknown), |source| {
                source.recorded_running_seat_ids_coverage.clone()
            });
    }
    target.seat_snapshot = source.seat_snapshot.clone();
}
