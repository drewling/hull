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
    for (state, catalog, percent, detail) in [
        (
            ContextUsage::Unknown,
            None,
            None,
            "Used: Unknown\nWindow: Unknown\nAwaiting a reported response",
        ),
        (
            ContextUsage::Unknown,
            Some(200_000),
            None,
            "Used: Unknown\nWindow: 200,000 tokens\nAwaiting a reported response",
        ),
        (
            ContextUsage::Latest(reported(80, None, Some(200))),
            None,
            None,
            "Used: Unknown\nWindow: 200 tokens\n80 uncached input tokens; cached input unknown\nLatest response",
        ),
        (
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
            "Used: 100 tokens\nWindow: 200 tokens\nRemaining: 100 tokens\nCache breakdown: Unknown\nCache hit rate: 40%\nLatest response",
        ),
        (
            ContextUsage::Latest(reported(10_000, Some(0), None)),
            Some(200_000),
            None,
            "Used: 10,000 tokens\nWindow: Unknown\nLatest response",
        ),
        (
            ContextUsage::Latest(reported(0, Some(0), Some(200_000))),
            None,
            Some(0),
            "Used: 0 tokens\nWindow: 200,000 tokens\nRemaining: 200,000 tokens\nLatest response",
        ),
        (
            ContextUsage::Latest(reported(6_000, Some(4_000), Some(200_000))),
            None,
            Some(5),
            "Used: 10,000 tokens\nWindow: 200,000 tokens\nRemaining: 190,000 tokens\nCache hit rate: 40%\nLatest response",
        ),
        (
            ContextUsage::Latest(reported(300_000, Some(0), Some(200_000))),
            None,
            Some(100),
            "Used: 300,000 tokens\nWindow: 200,000 tokens\nRemaining: 0 tokens\nLatest response\nCompact soon to keep room for replies",
        ),
    ] {
        let presentation = context_usage_presentation(state, catalog);
        assert_eq!(presentation.percent, percent, "{detail}");
        assert_eq!(presentation.detail, detail);
    }
}

#[test]
fn previous_reading_is_labeled_without_changing_usage() {
    let presentation = context_usage_presentation(
        ContextUsage::Previous(reported(10, Some(0), Some(100))),
        None,
    );
    assert_eq!(presentation.percent, Some(10));
    assert!(presentation.detail.ends_with("Previous reading"));
}

#[test]
fn visual_summary_keeps_exact_usage_cache_and_reading_state() {
    let presentation = context_usage_presentation(
        ContextUsage::Previous(reported(6_000, Some(4_000), Some(200_000))),
        None,
    );

    assert_eq!(presentation.used.as_deref(), Some("10,000 used"));
    assert_eq!(presentation.remaining.as_deref(), Some("190,000 remaining"));
    assert_eq!(presentation.window, "200,000 token window");
    assert_eq!(presentation.secondary, "Previous reading · 40% cache hit");
    assert!(presentation.warning.is_none());

    let unknown = context_usage_presentation(ContextUsage::Unknown, Some(200_000));
    assert!(unknown.used.is_none());
    assert_eq!(unknown.window, "200,000 token window");
    assert_eq!(unknown.secondary, "Waiting for a reported response");

    let partial =
        context_usage_presentation(ContextUsage::Latest(reported(80, None, Some(200))), None);
    assert_eq!(partial.used.as_deref(), Some("Usage unknown"));
    assert_eq!(partial.remaining, None);
    assert_eq!(partial.window, "200 token window");
    assert_eq!(
        partial.secondary,
        "Latest response · 80 uncached input tokens; cached input unknown"
    );

    let warning = context_usage_presentation(
        ContextUsage::Previous(reported(150_000, Some(20_000), Some(200_000))),
        None,
    );
    assert_eq!(warning.percent, Some(85));
    assert_eq!(warning.secondary, "Previous reading · 11% cache hit");
    assert_eq!(
        warning.warning.as_deref(),
        Some("Compact soon to keep room for replies")
    );
}
