use super::seat_rail_labels;

#[test]
fn rail_tooltip_distinguishes_stale_and_unknown_seats() {
    use hull_core::{AttentionReason, SeatAttention};
    let mut seat = crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
        .seats
        .into_iter()
        .find(|seat| {
            seat.attention
                == SeatAttention::NeedsAttention {
                    reason: AttentionReason::Stale,
                }
        })
        .expect("stale seat");
    seat.display_name = "Reviewer".into();
    let (accessible, tooltip) = seat_rail_labels(&seat);
    assert_eq!(accessible, "Reviewer, stale status");
    assert_eq!(tooltip, "Reviewer · Stale");
    seat.attention = SeatAttention::Unknown;
    let (accessible, tooltip) = seat_rail_labels(&seat);
    assert_eq!(accessible, "Reviewer, unknown status");
    assert_eq!(tooltip, "Reviewer · Unknown");
}
