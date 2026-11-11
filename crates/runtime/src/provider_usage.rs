use hull_core::{AttemptId, ResponseUsage, RunId, Scope, SeatId, TokenUsage};
use hull_providers::ProviderRateLimitWindow;

use super::{ContextUsage, ProviderId, RouteId, Runtime, RuntimeError, calculate_usage_cost};

pub(crate) fn context_usage(provider: &str, model: &str, tokens: TokenUsage) -> ContextUsage {
    // Adapters expose uncached input; only reported cache buckets add prompt tokens.
    let prompt_tokens = tokens
        .input
        .checked_add(tokens.cache_read.unwrap_or_default())
        .and_then(|input| input.checked_add(tokens.cache_write.unwrap_or_default()));
    let last_response_tokens = prompt_tokens
        .and_then(|prompt| prompt.checked_add(tokens.output))
        .filter(|tokens| *tokens > 0);
    let cache_hit_percent = prompt_tokens
        .filter(|prompt| *prompt > 0)
        .and_then(|prompt| match (tokens.cache_read, tokens.cache_write) {
            (Some(cached), Some(_)) => {
                u64::try_from(u128::from(cached) * 100 / u128::from(prompt)).ok()
            }
            _ => None,
        });

    ContextUsage {
        last_response_tokens,
        context_window_tokens: hull_providers::model_info_for(provider, model)
            .map(|info| info.context_window_tokens),
        cache_hit_percent,
    }
}

pub(crate) fn stored_context_usage(tokens: TokenUsage) -> ContextUsage {
    ContextUsage {
        last_response_tokens: tokens
            .input
            .checked_add(tokens.cache_read.unwrap_or_default())
            .and_then(|input| input.checked_add(tokens.cache_write.unwrap_or_default()))
            .and_then(|prompt| prompt.checked_add(tokens.output))
            .filter(|tokens| *tokens > 0),
        context_window_tokens: None,
        cache_hit_percent: None,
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
    /// Reads the latest persisted provider response's token footprint for one seat.
    ///
    /// Capacity is unknown because the usage table does not persist provider identity. Cache-hit
    /// rate is omitted because it stores omitted cache fields as zero.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or Store cannot read the usage row.
    pub async fn latest_context_usage_for_seat(
        &self,
        project: Option<hull_core::ProjectId>,
        seat: SeatId,
    ) -> Result<Option<ContextUsage>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let response = self
            .store_call(move |store| store.latest_response_usage_for_seat(project, seat))
            .await?;
        Ok(response.map(|response| stored_context_usage(response.tokens)))
    }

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
    use super::{context_usage, stored_context_usage};
    use crate::{ContextUsage, TokenUsage};

    #[test]
    fn context_usage_includes_reported_output_and_optional_cache_categories() {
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

        assert_eq!(usage.last_response_tokens, Some(120));
        assert_eq!(usage.context_window_tokens, Some(1_050_000));
        assert_eq!(usage.cache_hit_percent, Some(40));
    }

    #[test]
    fn context_usage_uses_uncached_input_when_provider_omits_cache_write() {
        let missing_cache_write = context_usage(
            "openai",
            hull_providers::DEFAULT_OPENAI_MODEL,
            TokenUsage {
                input: 50,
                output: 20,
                cache_read: Some(10),
                cache_write: None,
                cache_write_details: None,
            },
        );
        assert_eq!(missing_cache_write.last_response_tokens, Some(80));
        assert_eq!(missing_cache_write.cache_hit_percent, None);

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
        assert_eq!(unknown_model.last_response_tokens, Some(70));
        assert_eq!(unknown_model.context_window_tokens, None);
    }

    #[test]
    fn stored_usage_does_not_infer_provider_capacity_or_cache_rate() {
        let usage = stored_context_usage(TokenUsage {
            input: 50,
            output: 20,
            cache_read: Some(0),
            cache_write: Some(0),
            cache_write_details: None,
        });

        assert_eq!(usage.last_response_tokens, Some(70));
        assert_eq!(usage.context_window_tokens, None);
        assert_eq!(usage.cache_hit_percent, None);
    }

    #[test]
    fn stored_usage_is_unknown_when_latest_response_has_no_reported_tokens() {
        assert_eq!(
            stored_context_usage(TokenUsage::default()),
            ContextUsage::default()
        );
    }
}
