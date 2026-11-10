//! The one model catalog: limits, capabilities and standard API rates for every model Hull offers.
//!
//! Model id literals live here and in tests only (`scripts/check` enforces it). A model without
//! `rates` shows "tokens only" instead of a cost; never put a price here that was not read from
//! the provider's published page.
//!
//! Sources, checked 2026-11-09:
//! - Anthropic limits: <https://platform.claude.com/docs/en/models/overview>
//! - Anthropic rates and cache lifetime buckets: <https://platform.claude.com/docs/en/about-claude/pricing>
//! - OpenAI limits: <https://developers.openai.com/api/docs/models>
//! - OpenAI standard global rates, including 30m/12h cache writes, and the 272K short-context
//!   threshold: <https://developers.openai.com/api/docs/pricing>
//!
//! OpenAI plan-session estimates are API-equivalent, not actual ChatGPT subscription charges.
//! Only standard short-context rates are listed: cost is unknown when one request's input
//! exceeds the model's `max_input_tokens` (Anthropic Haiku 100K, OpenAI 272K), where the
//! providers charge a different rate.

use hull_core::{CacheWriteDetails, CostAmount, CurrencyCode, TokenUsage};

/// Immutable revision used for every usage record produced by this binary.
pub const PRICE_CATALOG_REVISION: &str = "hull-api-standard-global-2026-11-09-v1";

/// Model Hull uses for OpenAI routes it creates itself.
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-6-luna";
/// Model Hull uses for Anthropic routes it creates itself.
pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-haiku-5-5";

const RATE_SCALE: u128 = 10_000;
const ROUNDING_HALF: u128 = RATE_SCALE / 2;

/// USD per million tokens, scaled by 10,000 to preserve published decimal rates. Cache writes
/// are Anthropic 5m and 1h, or OpenAI 30m and 12h.
#[derive(Clone, Copy, Debug)]
pub struct Rates {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write_short: u64,
    pub cache_write_long: u64,
    pub output: u64,
    /// Largest single-request input the listed rates cover.
    pub max_input_tokens: Option<u64>,
}

/// Published limits, capabilities and rates for one canonical `Route.model` id.
#[derive(Clone, Copy, Debug)]
pub struct ModelInfo {
    pub id: &'static str,
    pub provider: &'static str,
    pub context_window_tokens: u32,
    pub max_output_tokens: u32,
    pub rates: Option<Rates>,
    pub native_search: bool,
    pub exact_token_count: bool,
}

const ANTHROPIC_CONTEXT: u32 = 1_000_000;
const OPENAI_CONTEXT: u32 = 1_050_000;
const OUTPUT_LIMIT: u32 = 128_000;
const OPENAI_SHORT_CONTEXT: u64 = 272_000;

const MODELS: &[ModelInfo] = &[
    ModelInfo {
        id: DEFAULT_ANTHROPIC_MODEL,
        provider: "anthropic",
        context_window_tokens: ANTHROPIC_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 1_000,             // $0.10 / MTok, prompts up to 100K tokens
            cache_read: 100,          // $0.01 / MTok
            cache_write_short: 1_250, // $0.125 / MTok
            cache_write_long: 2_000,  // $0.20 / MTok
            output: 5_000,            // $0.50 / MTok
            max_input_tokens: Some(100_000),
        }),
        native_search: true,
        exact_token_count: true,
    },
    ModelInfo {
        id: "claude-sonnet-5-5",
        provider: "anthropic",
        context_window_tokens: ANTHROPIC_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 20_000,             // $2.00 / MTok
            cache_read: 1_000,         // $0.10 / MTok
            cache_write_short: 25_000, // $2.50 / MTok
            cache_write_long: 40_000,  // $4.00 / MTok
            output: 100_000,           // $10.00 / MTok
            max_input_tokens: None,
        }),
        native_search: true,
        exact_token_count: true,
    },
    ModelInfo {
        id: "claude-opus-5-5",
        provider: "anthropic",
        context_window_tokens: ANTHROPIC_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 40_000,             // $4.00 / MTok
            cache_read: 2_000,         // $0.20 / MTok
            cache_write_short: 50_000, // $5.00 / MTok
            cache_write_long: 80_000,  // $8.00 / MTok
            output: 200_000,           // $20.00 / MTok
            max_input_tokens: None,
        }),
        native_search: true,
        exact_token_count: true,
    },
    ModelInfo {
        id: DEFAULT_OPENAI_MODEL,
        provider: "openai",
        context_window_tokens: OPENAI_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 1_000,             // $0.10 / MTok, short context
            cache_read: 100,          // $0.01 / MTok
            cache_write_short: 1_250, // $0.125 / MTok
            cache_write_long: 2_500,  // $0.25 / MTok
            output: 5_000,            // $0.50 / MTok
            max_input_tokens: Some(OPENAI_SHORT_CONTEXT),
        }),
        native_search: true,
        exact_token_count: true,
    },
    ModelInfo {
        id: "gpt-6-astra",
        provider: "openai",
        context_window_tokens: OPENAI_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 100_000,             // $10.00 / MTok
            cache_read: 10_000,         // $1.00 / MTok
            cache_write_short: 125_000, // $12.50 / MTok
            cache_write_long: 250_000,  // $25.00 / MTok
            output: 500_000,            // $50.00 / MTok
            max_input_tokens: Some(OPENAI_SHORT_CONTEXT),
        }),
        native_search: true,
        exact_token_count: false,
    },
    ModelInfo {
        id: "gpt-6.1-sol",
        provider: "openai",
        context_window_tokens: OPENAI_CONTEXT,
        max_output_tokens: OUTPUT_LIMIT,
        rates: Some(Rates {
            input: 20_000,             // $2.00 / MTok
            cache_read: 1_000,         // $0.10 / MTok
            cache_write_short: 25_000, // $2.50 / MTok
            cache_write_long: 50_000,  // $5.00 / MTok
            output: 100_000,           // $10.00 / MTok
            max_input_tokens: Some(OPENAI_SHORT_CONTEXT),
        }),
        native_search: true,
        exact_token_count: false,
    },
];

/// Returns the catalog entry for the exact canonical `Route.model` id.
///
/// Unknown ids deliberately return `None`. Callers that need a provider-mandated limit must
/// choose and document their own fallback rather than treating an unknown model as known.
#[must_use]
pub fn model_info(model_id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|info| info.id == model_id)
}

/// Whether `provider`'s own web search tool works with `model_id`.
#[must_use]
pub fn supports_native_search(provider: &str, model_id: &str) -> bool {
    model_info(model_id).is_some_and(|info| info.provider == provider && info.native_search)
}

/// Whether `provider` can count a request's input tokens exactly for `model_id`.
#[must_use]
pub fn supports_exact_token_count(provider: &str, model_id: &str) -> bool {
    model_info(model_id).is_some_and(|info| info.provider == provider && info.exact_token_count)
}

/// Calculates an API-equivalent standard-rate estimate for a reported provider usage.
///
/// Returns `None` when the model or billing bucket is unknown, the usage breakdown is
/// ambiguous, or checked arithmetic cannot represent the result. Rounding is performed once,
/// half-up, after summing every token category into USD micros.
pub fn calculate_usage_cost(provider: &str, model: &str, usage: TokenUsage) -> Option<CostAmount> {
    let info = model_info(model).filter(|info| info.provider == provider)?;
    let rates = info.rates?;
    // For cost estimation only, treat omitted cache counters as zero. Keep persisted fields
    // unknown so usage displays remain honest. Cache writes stay ambiguous when bucket details
    // exist without a total.
    let cache_read = usage.cache_read.unwrap_or_default();
    let cache_write = match (usage.cache_write, usage.cache_write_details) {
        (Some(count), _) => count,
        (None, None) => 0,
        (None, Some(_)) => return None,
    };
    // Long-context tiers apply to the whole prompt. Anthropic reports cached tokens outside
    // `input`; OpenAI already includes them.
    let prompt_tokens = match provider {
        "anthropic" => usage
            .input
            .checked_add(cache_read)?
            .checked_add(cache_write)?,
        _ => usage.input,
    };
    if rates
        .max_input_tokens
        .is_some_and(|maximum| prompt_tokens > maximum)
    {
        return None;
    }

    let uncached_input = match provider {
        "anthropic" => usage.input,
        _ => usage
            .input
            .checked_sub(cache_read.checked_add(cache_write)?)?,
    };

    let mut total = 0_u128;
    add_cost(&mut total, uncached_input, rates.input)?;
    add_cost(&mut total, cache_read, rates.cache_read)?;
    add_cost(&mut total, usage.output, rates.output)?;

    if cache_write > 0 {
        let details = usage.cache_write_details?;
        let (short, long) = cache_write_buckets(provider, details)?;
        if short.checked_add(long)? != cache_write {
            return None;
        }
        add_cost(&mut total, short, rates.cache_write_short)?;
        add_cost(&mut total, long, rates.cache_write_long)?;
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
}
