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
    
    use hull_core::{CacheWriteDetails, TokenUsage};
















}
