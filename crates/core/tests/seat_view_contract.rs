#![allow(dead_code, unused_imports)]
use hull_core::seat_view::{
    SeatUsage, UsageCoverage,
};
use hull_core::{
    CostAmount, CurrencyCode, UsageStatus,
};









#[test]
fn seat_usage_labels_partial_totals_and_preserves_mixed_cost_metadata() {
    let usage = SeatUsage {
        status: UsageStatus::Estimated,
        token_coverage: UsageCoverage::Complete,
        tokens: Some(hull_core::TokenUsage::default()),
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
    assert_eq!(value["cost_coverage"], "partial");
    assert_eq!(value["costs"].as_array().unwrap().len(), 2);
    assert_eq!(value["catalog_revisions"].as_array().unwrap().len(), 2);

    let decoded: SeatUsage = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, usage);
}
