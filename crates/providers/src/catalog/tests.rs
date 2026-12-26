use super::calculate_usage_cost;
use hull_core::{CacheWriteDetails, TokenUsage};

fn usage(
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cache_write_details: Option<CacheWriteDetails>,
) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read: Some(cache_read),
        cache_write: Some(cache_write),
        cache_write_details,
        context_total: None,
    }
}

#[test]
fn anthropic_cache_buckets_are_priced_without_double_counting_input() {
    let cost = calculate_usage_cost(
        "anthropic",
        "claude-sonnet-5-5",
        usage(
            1_000_000,
            1_000_000,
            1_000_000,
            1_000_000,
            Some(CacheWriteDetails::Anthropic {
                cache_write_5m: Some(1_000_000),
                cache_write_1h: Some(0),
            }),
        ),
    )
    .unwrap();

    assert_eq!(cost.micros, 14_600_000);
    assert_eq!(cost.currency.as_str(), "USD");
}

#[test]
fn openai_total_input_is_split_into_disjoint_cached_and_write_buckets() {
    let cost = calculate_usage_cost(
        "openai",
        "gpt-6-astra",
        usage(
            50_000,
            100_000,
            20_000,
            30_000,
            Some(CacheWriteDetails::OpenAi {
                cache_write_30m: Some(10_000),
                cache_write_12h: Some(20_000),
            }),
        ),
    )
    .unwrap();

    assert_eq!(cost.micros, 6_145_000);
}

#[test]
fn unknown_models_and_ambiguous_cache_usage_have_no_cost() {
    let split = Some(CacheWriteDetails::OpenAi {
        cache_write_30m: Some(1),
        cache_write_12h: Some(1),
    });
    for (provider, model, usage) in [
        ("other", "unknown", usage(1, 1, 0, 0, None)),
        (
            "anthropic",
            super::DEFAULT_ANTHROPIC_MODEL,
            usage(20_000, 10_000, 150_000, 0, None),
        ),
        ("openai", "gpt-6-astra", usage(272_001, 0, 0, 0, None)),
        ("anthropic", "claude-sonnet-5-5", usage(10, 2, 0, 4, None)),
        ("openai", "gpt-6-astra", usage(10, 2, 5, 4, split)),
    ] {
        assert!(
            calculate_usage_cost(provider, model, usage).is_none(),
            "{model}"
        );
    }
}

#[test]
fn omitted_cache_counters_are_zero_only_for_cost_estimates() {
    for (provider, model, input, micros) in [
        ("anthropic", "claude-sonnet-5-5", 1_000_000, 2_000_000),
        ("openai", "gpt-6.1-sol", 100_000, 200_000),
    ] {
        let omitted = TokenUsage {
            cache_read: None,
            cache_write: None,
            ..usage(input, 0, 0, 0, None)
        };
        let cost = calculate_usage_cost(provider, model, omitted).unwrap();
        assert_eq!(cost.micros, micros);
    }
}

#[test]
fn cost_rounds_once_half_up_and_returns_none_on_overflow() {
    let rounded =
        calculate_usage_cost("anthropic", "claude-sonnet-5-5", usage(0, 0, 5, 0, None)).unwrap();
    assert_eq!(rounded.micros, 1);

    assert!(
        calculate_usage_cost(
            "anthropic",
            "claude-sonnet-5-5",
            usage(u64::MAX, 0, 0, 0, None),
        )
        .is_none()
    );
}
