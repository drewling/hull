use hull_core::{CacheWriteDetails, CostAmount, CurrencyCode, TokenUsage};

/// Immutable revision used for every usage record produced by this binary.
pub const PRICE_CATALOG_REVISION: &str = "hull-api-standard-global-2026-10-22-v2";

const RATE_SCALE: u128 = 10_000;
const ROUNDING_HALF: u128 = RATE_SCALE / 2;

#[derive(Clone, Copy)]
enum InputSemantics {
    UncachedOnly,
    IncludesCachedBuckets,
}

#[derive(Clone, Copy)]
struct ModelRates {
    input_semantics: InputSemantics,
    input: u64,
    cached_input: u64,
    cache_write_5m: u64,
    cache_write_1h: u64,
    cache_write_30m: u64,
    cache_write_12h: u64,
    output: u64,
    max_input_tokens: Option<u64>,
}

// Prices are USD per million tokens, scaled by 10,000 to preserve published decimal rates.
// Rates and semantics checked 2026-10-22 against the primary provider sources:
// - Anthropic Sonnet 5.5: https://platform.claude.com/docs/en/models/sonnet-5-5/overview
// - Anthropic cache lifetime buckets: https://platform.claude.com/docs/en/build-with-claude/prompt-caching
// - OpenAI GPT-6.1 Sol standard global rates, including 30m/12h cache writes:
//   https://developers.openai.com/api/docs/pricing (checked 2026-10-22)
// - OpenAI GPT-6.1 Sol context threshold and Responses tool support:
//   https://developers.openai.com/api/docs/models/gpt-6.1-sol (checked 2026-10-22)
// - OpenAI usage/cache buckets: https://developers.openai.com/api/docs/guides/prompt-caching
// OpenAI plan-session estimates are API-equivalent, not actual ChatGPT subscription charges.
// This catalog covers standard global API rates only. GPT-6 Astra and GPT-6.1 Sol long-context
// rates are intentionally unknown when accumulated input may exceed the 272K short-context threshold.
fn model_rates(provider: &str, model: &str) -> Option<ModelRates> {
    match (provider, model) {
        ("anthropic", "claude-sonnet-5-5") => Some(ModelRates {
            input_semantics: InputSemantics::UncachedOnly,
            input: 20_000,          // $2.00 / MTok
            cached_input: 1_000,    // $0.10 / MTok
            cache_write_5m: 25_000, // $2.50 / MTok
            cache_write_1h: 40_000, // $4.00 / MTok
            cache_write_30m: 0,
            cache_write_12h: 0,
            output: 100_000, // $10.00 / MTok
            max_input_tokens: None,
        }),
        ("openai", "gpt-6-astra") => Some(ModelRates {
            input_semantics: InputSemantics::IncludesCachedBuckets,
            input: 100_000,       // $10.00 / MTok
            cached_input: 10_000, // $1.00 / MTok
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_30m: 125_000, // $12.50 / MTok
            cache_write_12h: 250_000, // $25.00 / MTok
            output: 500_000,          // $50.00 / MTok
            max_input_tokens: Some(272_000),
        }),
        ("openai", "gpt-6.1-sol") => Some(ModelRates {
            input_semantics: InputSemantics::IncludesCachedBuckets,
            input: 20_000,       // $2.00 / MTok, standard, short context
            cached_input: 1_000, // $0.10 / MTok
            cache_write_5m: 0,
            cache_write_1h: 0,
            cache_write_30m: 25_000, // $2.50 / MTok
            cache_write_12h: 50_000, // $5.00 / MTok
            output: 100_000,         // $10.00 / MTok
            max_input_tokens: Some(272_000),
        }),
        _ => None,
    }
}

/// Estimates the API-equivalent savings from reported cache-read tokens only.
///
/// Returns `None` when cache reads are unreported, the model or context price is unknown, or
/// checked arithmetic cannot represent the result. This does not include cache-write costs.
#[must_use]
pub fn calculate_cache_read_savings(
    provider: &str,
    model: &str,
    usage: &TokenUsage,
) -> Option<CostAmount> {
    let rates = model_rates(provider, model)?;
    let cache_read = usage.cache_read?;
    if rates
        .max_input_tokens
        .is_some_and(|maximum| usage.input > maximum)
    {
        return None;
    }
    let savings_rate = rates.input.checked_sub(rates.cached_input)?;
    let total = u128::from(cache_read).checked_mul(u128::from(savings_rate))?;
    let micros = total.checked_add(ROUNDING_HALF)?.checked_div(RATE_SCALE)?;
    Some(CostAmount {
        micros: u64::try_from(micros).ok()?,
        currency: CurrencyCode::new("USD").ok()?,
    })
}

/// Calculates an API-equivalent standard-rate estimate for a reported provider usage.
///
/// Returns `None` when the model or billing bucket is unknown, the usage breakdown is
/// ambiguous, or checked arithmetic cannot represent the result. Rounding is performed once,
/// half-up, after summing every token category into USD micros.
pub fn calculate_usage_cost(provider: &str, model: &str, usage: TokenUsage) -> Option<CostAmount> {
    let rates = model_rates(provider, model)?;
    // For cost estimation only, treat omitted cache counters as zero. Keep persisted fields
    // unknown so usage displays remain honest. Cache writes stay ambiguous when bucket details
    // exist without a total.
    let cache_read = usage.cache_read.unwrap_or_default();
    let cache_write = match (usage.cache_write, usage.cache_write_details) {
        (Some(count), _) => count,
        (None, None) => 0,
        (None, Some(_)) => return None,
    };
    if rates
        .max_input_tokens
        .is_some_and(|maximum| usage.input > maximum)
    {
        return None;
    }

    let uncached_input = match rates.input_semantics {
        InputSemantics::UncachedOnly => usage.input,
        InputSemantics::IncludesCachedBuckets => usage
            .input
            .checked_sub(cache_read.checked_add(cache_write)?)?,
    };

    let mut total = 0_u128;
    add_cost(&mut total, uncached_input, rates.input)?;
    add_cost(&mut total, cache_read, rates.cached_input)?;
    add_cost(&mut total, usage.output, rates.output)?;

    if cache_write > 0 {
        let details = usage.cache_write_details?;
        let (short, long) = cache_write_buckets(provider, details)?;
        if short.checked_add(long)? != cache_write {
            return None;
        }
        let (short_rate, long_rate) = match provider {
            "anthropic" => (rates.cache_write_5m, rates.cache_write_1h),
            "openai" => (rates.cache_write_30m, rates.cache_write_12h),
            _ => return None,
        };
        add_cost(&mut total, short, short_rate)?;
        add_cost(&mut total, long, long_rate)?;
    } else if usage
        .cache_write_details
        .is_some_and(cache_write_details_nonzero)
    {
        return None;
    }

    let micros = total.checked_add(ROUNDING_HALF)?.checked_div(RATE_SCALE)?;
    Some(CostAmount {
        micros: u64::try_from(micros).ok()?,
        currency: CurrencyCode::new("USD").ok()?,
    })
}

fn cache_write_buckets(provider: &str, details: CacheWriteDetails) -> Option<(u64, u64)> {
    match (provider, details) {
        (
            "anthropic",
            CacheWriteDetails::Anthropic {
                cache_write_5m: Some(short),
                cache_write_1h: Some(long),
            },
        )
        | (
            "openai",
            CacheWriteDetails::OpenAi {
                cache_write_30m: Some(short),
                cache_write_12h: Some(long),
            },
        ) => Some((short, long)),
        _ => None,
    }
}

fn cache_write_details_nonzero(details: CacheWriteDetails) -> bool {
    match details {
        CacheWriteDetails::Anthropic {
            cache_write_5m,
            cache_write_1h,
        } => cache_write_5m
            .into_iter()
            .chain(cache_write_1h)
            .any(|count| count > 0),
        CacheWriteDetails::OpenAi {
            cache_write_30m,
            cache_write_12h,
        } => cache_write_30m
            .into_iter()
            .chain(cache_write_12h)
            .any(|count| count > 0),
    }
}

fn add_cost(total: &mut u128, tokens: u64, rate_scaled: u64) -> Option<()> {
    let amount = u128::from(tokens).checked_mul(u128::from(rate_scaled))?;
    *total = total.checked_add(amount)?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{calculate_cache_read_savings, calculate_usage_cost};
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
                100_000,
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
        // Example: 12k input, 4k cached, and 7k writes split across 30m and 12h.
        let cost = calculate_usage_cost(
            "openai",
            "gpt-6-astra",
            usage(
                12_000,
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
                100_000,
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
            calculate_usage_cost("anthropic", "claude-sonnet-5-5", usage(10, 2, 0, 4, None),)
                .is_none()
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
    fn cache_read_savings_uses_catalog_rates_and_requires_reported_reads() {
        let anthropic = usage(1_000_000, 0, 1_000_000, 0, None);
        let openai = usage(100_000, 0, 100_000, 0, None);
        assert_eq!(
            calculate_cache_read_savings("anthropic", "claude-sonnet-5-5", &anthropic)
                .unwrap()
                .micros,
            1_900_000
        );
        assert_eq!(
            calculate_cache_read_savings("openai", "gpt-6.1-sol", &openai)
                .unwrap()
                .micros,
            190_000
        );
        assert!(calculate_cache_read_savings("other", "unknown", &anthropic).is_none());
        assert!(
            calculate_cache_read_savings(
                "anthropic",
                "claude-sonnet-5-5",
                &TokenUsage {
                    cache_read: None,
                    ..anthropic
                },
            )
            .is_none()
        );
    }

    #[test]
    fn cost_rounds_once_half_up_and_returns_none_on_overflow() {
        let rounded =
            calculate_usage_cost("anthropic", "claude-sonnet-5-5", usage(0, 0, 5, 0, None))
                .unwrap();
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
}
