use hull_core::ids::EventCursor;
use hull_core::seat_view::{SeatViewSnapshot, ViewAvailability};
use hull_core::{ProjectId, Timestamp};

#[test]
fn empty_roster_is_distinct_from_unavailable_roster() {
    let available = SeatViewSnapshot {
        project: ProjectId::new(),
        cursor: EventCursor::ZERO,
        observed_at: Timestamp::now(),
        availability: ViewAvailability::Available(()),
        seats: Vec::new(),
    };
    let unavailable = SeatViewSnapshot {
        availability: ViewAvailability::Unknown,
        ..available.clone()
    };

    let available_json = serde_json::to_value(&available).unwrap();
    let unavailable_json = serde_json::to_value(&unavailable).unwrap();
    assert_ne!(available_json, unavailable_json);
    assert_eq!(available_json["seats"], serde_json::json!([]));
    assert_eq!(available_json["availability"]["availability"], "available");
    assert_eq!(unavailable_json["availability"]["availability"], "unknown");

    let decoded: SeatViewSnapshot = serde_json::from_value(available_json).unwrap();
    assert_eq!(decoded, available);
}
