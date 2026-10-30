use hull_core::{CacheWriteDetails, TokenUsage};
use hull_providers::ProviderRateLimitWindow;

use super::{ProviderId, RouteId, Runtime, RuntimeError};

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

impl Runtime {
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

pub(crate) fn merge_usage(
    current: Option<TokenUsage>,
    next: Option<TokenUsage>,
) -> Option<TokenUsage> {
    match (current, next) {
        (Some(current), Some(next)) => {
            let cache_write_details = match (current.cache_write_details, next.cache_write_details)
            {
                (
                    Some(CacheWriteDetails::Anthropic {
                        cache_write_5m: current_short_bucket,
                        cache_write_1h: current_long_bucket,
                    }),
                    Some(CacheWriteDetails::Anthropic {
                        cache_write_5m: next_short_bucket,
                        cache_write_1h: next_long_bucket,
                    }),
                ) => Some(CacheWriteDetails::Anthropic {
                    cache_write_5m: merge_optional_count(current_short_bucket, next_short_bucket),
                    cache_write_1h: merge_optional_count(current_long_bucket, next_long_bucket),
                }),
                (
                    Some(CacheWriteDetails::OpenAi {
                        cache_write_30m: current_short_bucket,
                        cache_write_12h: current_long_bucket,
                    }),
                    Some(CacheWriteDetails::OpenAi {
                        cache_write_30m: next_short_bucket,
                        cache_write_12h: next_long_bucket,
                    }),
                ) => Some(CacheWriteDetails::OpenAi {
                    cache_write_30m: merge_optional_count(current_short_bucket, next_short_bucket),
                    cache_write_12h: merge_optional_count(current_long_bucket, next_long_bucket),
                }),
                (Some(details), None) if next.cache_write == Some(0) => Some(details),
                (None, Some(details)) if current.cache_write == Some(0) => Some(details),
                _ => None,
            };
            Some(TokenUsage {
                input: current.input.saturating_add(next.input),
                output: current.output.saturating_add(next.output),
                cache_read: merge_optional_count(current.cache_read, next.cache_read),
                cache_write: merge_optional_count(current.cache_write, next.cache_write),
                cache_write_details,
            })
        }
        (Some(current), None) => Some(current),
        (None, Some(next)) => Some(next),
        (None, None) => None,
    }
}

pub(crate) fn usage_counts_overflow(
    current: Option<&TokenUsage>,
    next: Option<&TokenUsage>,
) -> bool {
    match (current, next) {
        (Some(current), Some(next)) => {
            current.input.checked_add(next.input).is_none()
                || current.output.checked_add(next.output).is_none()
                || current
                    .cache_read
                    .zip(next.cache_read)
                    .is_some_and(|(left, right)| left.checked_add(right).is_none())
                || current
                    .cache_write
                    .zip(next.cache_write)
                    .is_some_and(|(left, right)| left.checked_add(right).is_none())
        }
        _ => false,
    }
}

fn merge_optional_count(current: Option<u64>, next: Option<u64>) -> Option<u64> {
    current?.checked_add(next?)
}
