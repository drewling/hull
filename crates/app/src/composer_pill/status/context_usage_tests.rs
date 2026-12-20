use super::context_usage_presentation;
use crate::transcript::ContextUsage;
use hull_core::TokenUsage;
use hull_runtime::ContextUsageSnapshot;

fn reported(input: u64, cached: Option<u64>, window: Option<u32>) -> ContextUsageSnapshot {
    ContextUsageSnapshot {
        tokens: TokenUsage {
            input,
            cache_read: cached,
            cache_write: cached.map(|_| 0),
            context_total: cached.and_then(|cached| input.checked_add(cached)),
            ..TokenUsage::default()
        },
        context_window_tokens: window,
    }
}

#[test]
fn context_usage_states_what_is_known_and_never_reads_unknown_as_zero() {
    for (state, catalog, percent, label) in [
        (
            ContextUsage::Unknown,
            None,
            None,
            "Context window unknown · Waiting for a reported response",
        ),
        (
            ContextUsage::Unknown,
            Some(200_000),
            None,
            "200,000 token window · Waiting for a reported response",
        ),
        (
            ContextUsage::Latest(reported(80, None, Some(200))),
            None,
            None,
            "Usage unknown · 200 token window · Latest response · 80 uncached input tokens; cached input unknown",
        ),
        (
            // A reported read without a reported write is a known breakdown.
            ContextUsage::Latest(ContextUsageSnapshot {
                tokens: TokenUsage {
                    input: 60,
                    cache_read: Some(40),
                    context_total: Some(100),
                    ..TokenUsage::default()
                },
                context_window_tokens: Some(200),
            }),
            None,
            Some(50),
            "100 used · 100 remaining · 200 token window · Latest response · 40% cache hit",
        ),
        (
            ContextUsage::Latest(ContextUsageSnapshot {
                tokens: TokenUsage {
                    input: 100,
                    context_total: Some(100),
                    ..TokenUsage::default()
                },
                context_window_tokens: Some(200),
            }),
            None,
            Some(50),
            "100 used · 100 remaining · 200 token window · Latest response · Cache breakdown unknown",
        ),
        (
            ContextUsage::Latest(reported(10_000, Some(0), None)),
            Some(200_000),
            None,
            "10,000 used · Context window unknown · Latest response",
        ),
        (
            ContextUsage::Latest(reported(0, Some(0), Some(200_000))),
            None,
            Some(0),
            "0 used · 200,000 remaining · 200,000 token window · Latest response",
        ),
        (
            ContextUsage::Previous(reported(6_000, Some(4_000), Some(200_000))),
            None,
            Some(5),
            "10,000 used · 190,000 remaining · 200,000 token window · Previous reading · 40% cache hit",
        ),
        (
            ContextUsage::Latest(reported(300_000, Some(0), Some(200_000))),
            None,
            Some(100),
            "300,000 used · 0 remaining · 200,000 token window · Latest response · Compact soon to keep room for replies",
        ),
    ] {
        let presentation = context_usage_presentation(state, catalog);
        assert_eq!(presentation.percent, percent, "{label}");
        assert_eq!(presentation.accessibility_label(), label);
    }
}
