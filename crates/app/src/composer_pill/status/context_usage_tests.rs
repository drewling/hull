use super::context_usage_presentation;
use crate::transcript::ContextUsage;
use hull_core::TokenUsage;
use hull_runtime::ContextUsageSnapshot;

#[test]
fn context_usage_rounds_the_reading_and_respects_output_reserves() {
    let unknown = context_usage_presentation(&ContextUsage::Unknown, Some(272_000), 90);
    assert_eq!(unknown.percent, None);
    assert!(unknown.figures.is_none());
    assert_eq!(unknown.details, [("Context window", "272,000".into())]);
    for (used, window, percent, remaining) in [
        (59_477, Some(272_000), Some(22), "212,523 left"),
        (0, Some(1_050_000), Some(0), "1,050,000 left"),
        (1_049_999, Some(1_050_000), Some(100), "1 left"),
        (300_000, Some(200_000), Some(100), "0 left"),
        (10, None, None, "– left"),
        (10, Some(0), None, "– left"),
    ] {
        let reading = ContextUsage::Reported(std::sync::Arc::new(ContextUsageSnapshot {
            model: "example".into(),
            route: hull_runtime::RouteId::from("route"),
            tokens: TokenUsage {
                cache_read: Some(used / 2),
                context_total: Some(used),
                ..TokenUsage::default()
            },
            context_window_tokens: window,
            request_output: Some(128_000),
        }));
        let shown = context_usage_presentation(&reading, None, 90);
        assert_eq!(shown.percent, percent);
        assert_eq!(shown.figures.as_ref().unwrap().1, remaining);
        if used == 59_477 {
            let label = shown.accessibility_label("Example");
            assert!(label.contains("Example, 22% used, 59,477 used, 212,523 left"));
            assert!(label.contains("Auto-compact at 144,000, Cache hit rate 50%"));
        }
    }
}
