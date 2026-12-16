use super::context_usage_presentation;
use hull_core::TokenUsage;
use hull_runtime::{ContextUsageSnapshot, ContextUsageState};

fn reported(input: u64, cached: Option<u64>, window: Option<u32>) -> ContextUsageState {
    ContextUsageState::Reported(ContextUsageSnapshot {
        tokens: TokenUsage {
            input,
            cache_read: cached,
            cache_write: cached.map(|_| 0),
            ..TokenUsage::default()
        },
        context_window_tokens: window,
    })
}

#[test]
fn context_usage_states_what_is_known_and_never_reads_unknown_as_zero() {
    for (state, catalog, percent, tooltip) in [
        (
            ContextUsageState::Unknown,
            None,
            None,
            "Context usage unknown\nShown after the next response that reports it.",
        ),
        (
            ContextUsageState::Unknown,
            Some(200_000),
            None,
            "Context usage unknown\nShown after the next response that reports it.\nWindow: 200,000 tokens",
        ),
        (
            reported(80, None, Some(200)),
            None,
            None,
            "Context usage unknown\n80 uncached input tokens reported; cached input unknown.\nWindow: 200 tokens",
        ),
        (
            reported(10_000, Some(0), None),
            Some(200_000),
            None,
            "10,000 tokens used\nThe model’s context window is unknown.",
        ),
        (
            reported(0, Some(0), Some(200_000)),
            None,
            Some(0),
            "0 of 200,000 tokens used (0%)\nReported by the latest response",
        ),
        (
            reported(6_000, Some(4_000), Some(200_000)),
            None,
            Some(5),
            "10,000 of 200,000 tokens used (5%)\nLatest response · 190,000 remaining\nCache hit rate 40%",
        ),
        (
            reported(300_000, Some(0), Some(200_000)),
            None,
            Some(100),
            "300,000 of 200,000 tokens used (100%)\nCompact soon to keep room for replies",
        ),
    ] {
        let presentation = context_usage_presentation(state, catalog);
        assert_eq!(presentation.percent, percent, "{tooltip}");
        assert_eq!(presentation.tooltip, tooltip);
    }
}
