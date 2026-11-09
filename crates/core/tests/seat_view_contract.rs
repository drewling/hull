use hull_core::ids::EventCursor;
use hull_core::seat_view::{SeatUsage, SeatViewSnapshot, UsageCoverage, ViewAvailability};
use hull_core::{CostAmount, CurrencyCode, ProjectId, Timestamp, UsageStatus};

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

#[test]
fn seat_usage_labels_partial_totals_and_preserves_mixed_cost_metadata() {
    let usage = SeatUsage {
        status: UsageStatus::Estimated,
        token_coverage: UsageCoverage::Complete,
        tokens: Some(hull_core::TokenUsage::default()),
        total_tokens: Some(0),
        cost_coverage: UsageCoverage::Partial,
        costs: vec![
            CostAmount {
                micros: 13,
                currency: CurrencyCode::new("EUR").unwrap(),
            },
            CostAmount {
                micros: 29,
                currency: CurrencyCode::new("USD").unwrap(),
            },
        ],
        catalog_revisions: vec!["catalog-a".into(), "catalog-b".into()],
    };

    let value = serde_json::to_value(&usage).unwrap();
    assert_eq!(value["token_coverage"], "complete");
    assert_eq!(value["total_tokens"], 0);
    assert_eq!(value["cost_coverage"], "partial");
    assert_eq!(value["costs"].as_array().unwrap().len(), 2);
    assert_eq!(value["catalog_revisions"].as_array().unwrap().len(), 2);

    let decoded: SeatUsage = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, usage);

    let mut legacy_value = serde_json::to_value(&usage).unwrap();
    legacy_value.as_object_mut().unwrap().remove("total_tokens");
    let legacy_decoded: SeatUsage = serde_json::from_value(legacy_value).unwrap();
    assert_eq!(legacy_decoded.total_tokens, None);
}
