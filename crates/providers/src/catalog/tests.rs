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
fn openai_documented_usage_example_prices_nested_cache_write_buckets() {
    // OpenAI's Responses usage shape places cache writes in input_tokens_details.
    // Example: 12k input, 4k cached, and 7k writes split across 30m and 12h, so 1k uncached.
    let cost = calculate_usage_cost(
        "openai",
        "gpt-6-astra",
        usage(
            1_000,
            0,
            4_000,
            7_000,
            Some(CacheWriteDetails::OpenAi {
                cache_write_30m: Some(3_000),
                cache_write_12h: Some(4_000),
            }),
        ),
    )
    .unwrap();

    assert_eq!(cost.micros, 151_500);
}

#[test]
fn openai_gpt_61_sol_standard_rates_include_disjoint_cache_buckets() {
    let cost = calculate_usage_cost(
        "openai",
        "gpt-6.1-sol",
        usage(
            50_000,
            10_000,
            20_000,
            30_000,
            Some(CacheWriteDetails::OpenAi {
                cache_write_30m: Some(10_000),
                cache_write_12h: Some(20_000),
            }),
        ),
    )
    .unwrap();

    assert_eq!(cost.micros, 327_000);
}

#[test]
fn unknown_models_and_ambiguous_cache_usage_have_no_cost() {
    assert!(calculate_usage_cost("other", "unknown", usage(1, 1, 0, 0, None)).is_none());
    assert!(
        calculate_usage_cost("openai", "gpt-6-astra", usage(272_001, 0, 0, 0, None),).is_none()
    );
    assert!(
        calculate_usage_cost("anthropic", "claude-sonnet-5-5", usage(10, 2, 0, 4, None),).is_none()
    );
    assert!(
        calculate_usage_cost(
            "openai",
            "gpt-6-astra",
            usage(
                10,
                2,
                5,
                4,
                Some(CacheWriteDetails::OpenAi {
                    cache_write_30m: Some(1),
                    cache_write_12h: Some(1),
                }),
            ),
        )
        .is_none()
    );
}

#[test]
fn omitted_cache_counters_are_zero_only_for_cost_estimates() {
    let anthropic = TokenUsage {
        input: 1_000_000,
        output: 0,
        cache_read: None,
        cache_write: None,
        cache_write_details: None,
    };
    let openai = TokenUsage {
        input: 100_000,
        output: 0,
        cache_read: None,
        cache_write: None,
        cache_write_details: None,
    };

    assert_eq!(
        calculate_usage_cost("anthropic", "claude-sonnet-5-5", anthropic)
            .unwrap()
            .micros,
        2_000_000
    );
    assert_eq!(
        calculate_usage_cost("openai", "gpt-6.1-sol", openai)
            .unwrap()
            .micros,
        200_000
    );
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

#[test]
fn default_models_are_priced_at_their_published_rates() {
    let haiku = calculate_usage_cost(
        "anthropic",
        super::DEFAULT_ANTHROPIC_MODEL,
        usage(100_000, 100_000, 0, 0, None),
    )
    .unwrap();
    assert_eq!(haiku.micros, 60_000);
    // Cached tokens count toward Haiku's 100K long-context threshold.
    assert!(
        calculate_usage_cost(
            "anthropic",
            super::DEFAULT_ANTHROPIC_MODEL,
            usage(20_000, 10_000, 150_000, 0, None),
        )
        .is_none()
    );
    let luna = calculate_usage_cost(
        "openai",
        super::DEFAULT_OPENAI_MODEL,
        usage(200_000, 200_000, 0, 0, None),
    )
    .unwrap();
    assert_eq!(luna.micros, 120_000);
}
