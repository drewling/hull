use super::context_usage_presentation;

#[test]
fn unknown_response_context_never_renders_as_zero_usage() {
    let presentation = context_usage_presentation(hull_runtime::ContextUsageState::Unknown);

    assert_eq!(presentation.percent, None);
    assert!(presentation.tooltip.contains("usage unknown"));
    assert!(presentation.tooltip.contains("remaining tokens unknown"));
    assert!(presentation.tooltip.contains("cache hit rate unknown"));
    assert!(presentation.tooltip.contains("context window unknown"));
}

#[test]
fn incomplete_cache_breakdown_keeps_total_and_remaining_unknown() {
    let presentation = context_usage_presentation(hull_runtime::ContextUsageState::Reported(
        hull_runtime::ContextUsageSnapshot {
            tokens: hull_core::TokenUsage {
                input: 80,
                cache_read: Some(5),
                ..hull_core::TokenUsage::default()
            },
            context_window_tokens: Some(200),
        },
    ));

    assert_eq!(presentation.percent, None);
    assert!(presentation.tooltip.contains("uncached input 80 tokens"));
    assert!(presentation.tooltip.contains("remaining tokens unknown"));
    assert!(presentation.tooltip.contains("cache hit rate unknown"));
}

#[test]
fn complete_cache_breakdown_shows_usage_remaining_and_hit_rate() {
    let presentation = context_usage_presentation(hull_runtime::ContextUsageState::Reported(
        hull_runtime::ContextUsageSnapshot {
            tokens: hull_core::TokenUsage {
                input: 80,
                cache_read: Some(5),
                cache_write: Some(15),
                ..hull_core::TokenUsage::default()
            },
            context_window_tokens: Some(200),
        },
    ));

    assert_eq!(presentation.percent, Some(50));
    assert!(presentation.tooltip.contains("usage 100 tokens"));
    assert!(presentation.tooltip.contains("remaining tokens 100 tokens"));
    assert!(presentation.tooltip.contains("cache hit rate 5%"));
}
