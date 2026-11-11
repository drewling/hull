use hull_core::{AttemptId, ResponseUsage, RunId, Scope, SeatId, TokenUsage};
use hull_providers::ProviderRateLimitWindow;

use super::{ContextUsage, ProviderId, RouteId, Runtime, RuntimeError, calculate_usage_cost};

pub(crate) fn context_usage(provider: &str, model: &str, tokens: TokenUsage) -> ContextUsage {
    let used_tokens = tokens
        .cache_read
        .zip(tokens.cache_write)
        .and_then(|(cache_read, cache_write)| {
            tokens
                .input
                .checked_add(cache_read)?
                .checked_add(cache_write)
        })
        .filter(|tokens| *tokens > 0);
    let cache_hit_percent = used_tokens.and_then(|prompt| {
        tokens
            .cache_read
            .and_then(|cached| u64::try_from(u128::from(cached) * 100 / u128::from(prompt)).ok())
    });

    ContextUsage {
        used_tokens,
        context_window_tokens: hull_providers::model_info_for(provider, model)
            .map(|info| info.context_window_tokens),
        cache_hit_percent,
    }
}

/// Current in-memory rate-limit view for one configured OAuth route.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsageSnapshot {
    pub provider_id: ProviderId,
    pub provider_name: String,
    pub route_id: RouteId,
    /// OAuth subscription plan quota is not exposed by this snapshot.
    pub plan_name: Option<String>,
    pub windows: Vec<ProviderUsageWindow>,
}

/// A documented request-rate or token-rate window, or Unknown when response headers were absent.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsageWindow {
    pub label: String,
    pub used_fraction: Option<f32>,
    pub resets_at_unix_seconds: Option<u64>,
}

/// Which provider response a usage row belongs to.
#[derive(Clone, Copy)]
pub(crate) struct ResponseSource<'a> {
    pub run: RunId,
    pub attempt: AttemptId,
    pub seat: SeatId,
    /// None for the Hull lead, whose usage belongs to no project.
    pub scope: Option<Scope>,
    pub provider: &'a str,
    pub model: &'a str,
}

impl Runtime {
    /// Writes one provider response's usage. A failed write is logged, not fatal: usage is
    /// bookkeeping and the turn's outcome must not depend on it. `None` means the provider
    /// reported nothing, which is stored as zero tokens with an unknown cost.
    pub(crate) async fn record_response_usage(
        &self,
        source: ResponseSource<'_>,
        tokens: Option<TokenUsage>,
    ) {
        let cost_microusd = tokens
            .and_then(|tokens| calculate_usage_cost(source.provider, source.model, tokens))
            .map(|cost| cost.micros);
        let usage = ResponseUsage {
            run: source.run,
            attempt: source.attempt,
            seat: source.seat,
            project: source.scope.as_ref().map(Scope::project),
            mission: source.scope.and_then(|scope| scope.mission()),
            model: source.model.to_owned(),
            tokens: tokens.unwrap_or_default(),
            cost_microusd,
        };
        if let Err(error) = self
            .store_call(move |store| store.record_usage(&usage))
            .await
        {
            tracing::warn!(error = %error, "could not record provider usage");
        }
    }

    /// Returns documented rate-limit headers observed on OAuth responses, with Unknown windows
    /// for configured OAuth routes that have not returned usable headers yet. Route configuration
    /// is non-secret metadata; this read never checks the Keychain or other credential storage.
    /// This is not plan quota data.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or its usage snapshot is poisoned.
    pub fn provider_usage_snapshot(&self) -> Result<Vec<ProviderUsageSnapshot>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let observations = self
            .inner
            .provider_rate_limits
            .lock()
            .map_err(|_| RuntimeError::ProviderUsageUnavailable)?
            .clone();
        let mut snapshots = Vec::new();
        let registry = self.route_registry_snapshot()?;
        for route in registry.routes.values() {
            let Some(provider) = registry.providers.get(&route.provider) else {
                continue;
            };
            let Some(kinds) = provider.adapter.oauth_rate_limit_window_kinds(route) else {
                continue;
            };
            let observed = observations.get(&route.id);
            let windows = kinds
                .into_iter()
                .map(|kind| {
                    let current =
                        observed.and_then(|values| values.iter().find(|value| value.kind == kind));
                    ProviderUsageWindow {
                        label: kind.label().to_owned(),
                        used_fraction: current.and_then(|value| value.used_fraction),
                        resets_at_unix_seconds: current
                            .and_then(|value| value.resets_at_unix_seconds),
                    }
                })
                .collect();
            snapshots.push(ProviderUsageSnapshot {
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                route_id: route.id.clone(),
                plan_name: None,
                windows,
            });
        }
        snapshots.sort_by(|left, right| {
            left.provider_id
                .as_str()
                .cmp(right.provider_id.as_str())
                .then_with(|| left.route_id.as_str().cmp(right.route_id.as_str()))
        });
        Ok(snapshots)
    }

    pub(super) fn observe_rate_limit_window(
        &self,
        route: &RouteId,
        window: ProviderRateLimitWindow,
    ) {
        let Ok(mut observations) = self.inner.provider_rate_limits.lock() else {
            return;
        };
        let route_windows = observations.entry(route.clone()).or_default();
        route_windows.retain(|observed| observed.kind != window.kind);
        route_windows.push(window);
    }
}

#[cfg(test)]
mod tests {
    use super::context_usage;
    use crate::TokenUsage;

    #[test]
    fn context_usage_sums_reported_prompt_categories_and_uses_exact_model_capacity() {
        let usage = context_usage(
            "openai",
            hull_providers::DEFAULT_OPENAI_MODEL,
            TokenUsage {
                input: 50,
                output: 20,
                cache_read: Some(40),
                cache_write: Some(10),
                cache_write_details: None,
            },
        );

        assert_eq!(usage.used_tokens, Some(100));
        assert_eq!(usage.context_window_tokens, Some(1_050_000));
        assert_eq!(usage.cache_hit_percent, Some(40));
    }

    #[test]
    fn context_usage_stays_unknown_when_provider_omits_input_categories_or_model_limit() {
        let missing_cache = context_usage(
            "openai",
            hull_providers::DEFAULT_OPENAI_MODEL,
            TokenUsage {
                input: 50,
                output: 20,
                cache_read: None,
                cache_write: Some(0),
                cache_write_details: None,
            },
        );
        assert_eq!(missing_cache.used_tokens, None);
        assert_eq!(missing_cache.cache_hit_percent, None);

        let unknown_model = context_usage(
            "openai",
            "unlisted-model",
            TokenUsage {
                input: 50,
                output: 20,
                cache_read: Some(0),
                cache_write: Some(0),
                cache_write_details: None,
            },
        );
        assert_eq!(unknown_model.used_tokens, Some(50));
        assert_eq!(unknown_model.context_window_tokens, None);
    }
}
