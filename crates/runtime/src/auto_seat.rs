//! Shared Auto and explicit-seat selection rules for new work.

use hull_core::{
    AttentionReason, DeliveryPolicy, SeatAttention, SeatId, SeatLifecycleState, SeatView,
    SeatViewSnapshot, ViewAvailability,
};

/// Returns seats that can receive new work, ordered by Auto-selection preference.
///
/// Automatic-policy seats come before paused-policy seats. Within each policy, awake and
/// idle-pending seats come first, followed by dormant seats, then seats whose lifecycle is
/// unknown. Ties are stable by seat ID. Unavailable snapshots and seats that need attention other
/// than a prior failure, are already running, or have unavailable current-run data are excluded.
#[must_use]
pub fn eligible_seat_ids(snapshot: &SeatViewSnapshot) -> Vec<SeatId> {
    if !matches!(snapshot.availability, ViewAvailability::Available(())) {
        return Vec::new();
    }

    let mut seats = snapshot
        .seats
        .iter()
        .filter_map(|seat| eligible_priority(seat).map(|priority| (priority, seat.seat)))
        .collect::<Vec<_>>();
    seats.sort_unstable();
    seats.into_iter().map(|(_, seat)| seat).collect()
}

fn eligible_priority(seat: &SeatView) -> Option<(u8, u8)> {
    let policy_priority = match &seat.delivery.desired_policy {
        ViewAvailability::Available(DeliveryPolicy::Automatic) => 0,
        ViewAvailability::Available(DeliveryPolicy::Paused) => 1,
        _ => return None,
    };

    if !matches!(
        seat.attention,
        SeatAttention::None
            | SeatAttention::NeedsAttention {
                reason: AttentionReason::Failed
            }
    ) || !matches!(&seat.current_run, ViewAvailability::Available(None))
    {
        return None;
    }

    match &seat.lifecycle {
        ViewAvailability::Available(
            SeatLifecycleState::Awake | SeatLifecycleState::IdlePending,
        ) => Some((policy_priority, 0)),
        ViewAvailability::Available(SeatLifecycleState::Dormant) => Some((policy_priority, 1)),
        ViewAvailability::Unknown => Some((policy_priority, 2)),
        ViewAvailability::Unavailable | ViewAvailability::Unsupported => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, QuiescenceState,
        SeatDeliveryControl,
    };

    fn seat_view(seat: SeatId, lifecycle: ViewAvailability<SeatLifecycleState>) -> SeatView {
        SeatView {
            project: hull_core::ProjectId::new(),
            seat,
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "seat".to_owned(),
            lifecycle,
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(None),
            current_run: ViewAvailability::Available(None),
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::NeverActive,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Open,
                execution: ExecutionState::Idle,
                quiescence: QuiescenceState::Quiescent,
                control_revision: ViewAvailability::Available(0),
                held_delivery_count: ViewAvailability::Available(0),
                reason: None,
            },
        }
    }

    #[test]
    fn eligible_seats_prioritize_active_then_dormant_then_unknown_and_exclude_busy_seats() {
        let awake_later_id = SeatId::new();
        let awake_first_id = SeatId::new();
        let dormant_id = SeatId::new();
        let unknown_id = SeatId::new();
        let mut needs_attention = seat_view(
            SeatId::new(),
            ViewAvailability::Available(SeatLifecycleState::Awake),
        );
        needs_attention.attention = SeatAttention::NeedsAttention {
            reason: hull_core::AttentionReason::Waiting,
        };
        let mut running = seat_view(
            SeatId::new(),
            ViewAvailability::Available(SeatLifecycleState::Awake),
        );
        running.current_run = ViewAvailability::Available(Some(hull_core::RunId::new()));

        let mut snapshot = SeatViewSnapshot {
            project: hull_core::ProjectId::new(),
            cursor: hull_core::EventCursor::new(0),
            observed_at: hull_core::Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![
                seat_view(
                    dormant_id,
                    ViewAvailability::Available(SeatLifecycleState::Dormant),
                ),
                seat_view(unknown_id, ViewAvailability::Unknown),
                seat_view(
                    awake_later_id,
                    ViewAvailability::Available(SeatLifecycleState::IdlePending),
                ),
                seat_view(
                    awake_first_id,
                    ViewAvailability::Available(SeatLifecycleState::Awake),
                ),
                needs_attention,
                running,
            ],
        };
        let mut expected_awake = [awake_later_id, awake_first_id];
        expected_awake.sort_unstable();
        assert_eq!(
            eligible_seat_ids(&snapshot),
            vec![expected_awake[0], expected_awake[1], dormant_id, unknown_id]
        );

        snapshot.availability = ViewAvailability::Unknown;
        assert_eq!(eligible_seat_ids(&snapshot), Vec::<SeatId>::new());
    }

    #[test]
    fn failed_attention_is_eligible_only_when_no_run_is_active() {
        let seat_id = SeatId::new();
        let mut failed = seat_view(
            seat_id,
            ViewAvailability::Available(SeatLifecycleState::Awake),
        );
        failed.attention = SeatAttention::NeedsAttention {
            reason: AttentionReason::Failed,
        };
        let mut snapshot = SeatViewSnapshot {
            project: hull_core::ProjectId::new(),
            cursor: hull_core::EventCursor::new(0),
            observed_at: hull_core::Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![failed.clone()],
        };
        assert_eq!(eligible_seat_ids(&snapshot), vec![seat_id]);

        failed.current_run = ViewAvailability::Available(Some(hull_core::RunId::new()));
        snapshot.seats = vec![failed];
        assert_eq!(eligible_seat_ids(&snapshot), Vec::<SeatId>::new());
    }

    #[test]
    fn automatic_seats_precede_paused_and_unknown_policy_is_excluded() {
        let paused_id = SeatId::new();
        let automatic_id = SeatId::new();
        let unknown_id = SeatId::new();
        let mut paused = seat_view(
            paused_id,
            ViewAvailability::Available(SeatLifecycleState::Awake),
        );
        paused.delivery.desired_policy = ViewAvailability::Available(DeliveryPolicy::Paused);
        let automatic = seat_view(
            automatic_id,
            ViewAvailability::Available(SeatLifecycleState::Dormant),
        );
        let mut unknown = seat_view(
            unknown_id,
            ViewAvailability::Available(SeatLifecycleState::Awake),
        );
        unknown.delivery.desired_policy = ViewAvailability::Unknown;
        let snapshot = SeatViewSnapshot {
            project: hull_core::ProjectId::new(),
            cursor: hull_core::EventCursor::new(0),
            observed_at: hull_core::Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![unknown, paused, automatic],
        };

        assert_eq!(eligible_seat_ids(&snapshot), vec![automatic_id, paused_id]);
    }
}
