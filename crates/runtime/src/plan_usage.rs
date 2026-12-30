//! One cached reading of each connected subscription's limits, shared by every view.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use hull_core::Timestamp;
use hull_providers::{PlanUsage, ProviderError, RouteId};
use tokio::sync::OnceCell;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{Runtime, auth::AuthProvider};

/// How long a reading, or a failure, stands before the provider is asked again.
const PLAN_USAGE_AGE: Duration = Duration::from_secs(300);
/// Sooner once a window it names has reset.
const RESET_RETRY: Duration = Duration::from_secs(60);

/// One subscription as the sidebar shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SubscriptionUsage {
    pub route: RouteId,
    pub provider: AuthProvider,
    /// When the provider was last asked.
    pub checked: Timestamp,
    /// The last successful reading; `None` when none has succeeded.
    pub usage: Option<(PlanUsage, Timestamp)>,
    /// Why the latest read failed. With a reading, that reading is stale.
    pub problem: Option<String>,
}

/// Lives in the route registry, so changing a connection starts it afresh.
#[derive(Default)]
pub(crate) struct PlanUsageCache {
    /// Locked only to hand out a reading, never across a request.
    entries: Mutex<HashMap<RouteId, Arc<Reading>>>,
}

/// One account's read, shared by every caller that arrives while it is current.
#[derive(Default)]
struct Reading {
    previous: Option<(PlanUsage, Timestamp)>,
    read: OnceCell<(Instant, SubscriptionUsage)>,
}

impl PlanUsageCache {
    fn reading(&self, id: &RouteId) -> Arc<Reading> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let reading = entries.entry(id.clone()).or_default();
        if let Some((read, entry)) = reading.read.get() {
            // A window that has since reset is read again at once, unless the read failed.
            let reset = entry.problem.is_none()
                && entry.usage.iter().any(|(usage, _)| {
                    usage
                        .windows
                        .iter()
                        .any(|window| window.resets_at.is_some_and(|at| at <= Timestamp::now()))
                });
            if read.elapsed() >= if reset { RESET_RETRY } else { PLAN_USAGE_AGE } {
                *reading = Arc::new(Reading {
                    previous: entry.usage.clone(),
                    read: OnceCell::new(),
                });
            }
        }
        Arc::clone(reading)
    }
}

impl Runtime {
    /// Each signed-in Claude and `ChatGPT` subscription's limits, asking the provider only when the
    /// last reading is old. Accounts are read side by side; concurrent callers share each read.
    pub async fn plan_usage(&self, cancellation: CancellationToken) -> Vec<SubscriptionUsage> {
        let Ok(registry) = self.route_registry_snapshot() else {
            return Vec::new();
        };
        let reads = registry
            .host_settings
            .iter()
            .flat_map(crate::HostProviderRouteSettings::subscriptions)
            .map(|(id, provider)| {
                let reading = registry.plan_usage.reading(id);
                let (registry, cancellation) = (&registry, cancellation.clone());
                async move {
                    reading
                        .read
                        .get_or_try_init(|| async {
                            // Quitting must not start another read, or a token refresh with it.
                            if cancellation.is_cancelled() {
                                return Err(());
                            }
                            let route = registry.routes.get(id).and_then(|route| {
                                Some((route, registry.providers.get(&route.provider)?))
                            });
                            let result = match route {
                                Some((route, registered)) => {
                                    registered
                                        .adapter
                                        .plan_usage(route, cancellation.clone())
                                        .await
                                }
                                None => Err(ProviderError::UnsupportedCapability),
                            };
                            let (usage, problem) = match result {
                                Ok(usage) => (Some((usage, Timestamp::now())), None),
                                Err(ProviderError::Cancelled) => return Err(()),
                                Err(error) => {
                                    tracing::warn!(route = %id.as_str(), kind = ?error.failure_kind(), "could not read plan usage");
                                    (reading.previous.clone(), Some(problem(&error).to_owned()))
                                }
                            };
                            let entry = SubscriptionUsage {
                                route: id.clone(),
                                provider,
                                checked: Timestamp::now(),
                                usage,
                                problem,
                            };
                            Ok((Instant::now(), entry))
                        })
                        .await
                        .ok()
                        .map(|(_, entry)| entry.clone())
                }
            });
        join_all(reads).await.into_iter().flatten().collect()
    }
}

/// A short reason that never carries the provider's text.
fn problem(error: &ProviderError) -> &'static str {
    match error.failure_kind() {
        hull_providers::FailureKind::Authentication => "Sign in again in Settings > Providers.",
        hull_providers::FailureKind::RateLimited => "The provider asked Hull to wait.",
        _ => "The provider didn't report usage.",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use hull_providers::{
        Provider, ProviderFuture, ProviderRequest, ProviderStream, Route, UsageWindow,
    };

    use super::*;
    use crate::{ConfiguredRouteSummary, HostProviderRouteSettings};

    #[derive(Default)]
    struct Limits {
        reads: AtomicUsize,
        next: Mutex<Option<PlanUsage>>,
    }

    impl Provider for Limits {
        fn stream(
            &self,
            _: ProviderRequest,
            _: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async { Err(ProviderError::UnsupportedCapability) })
        }

        fn plan_usage(
            &self,
            _: &Route,
            _: CancellationToken,
        ) -> ProviderFuture<'_, Result<PlanUsage, ProviderError>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let next = self.next.lock().unwrap().take();
            Box::pin(async { next.ok_or(ProviderError::Protocol) })
        }
    }

    fn signed_in(route: &Route) -> HostProviderRouteSettings {
        HostProviderRouteSettings {
            request_defaults: Vec::new(),
            configured_routes: vec![route.id.clone()],
            route_summaries: vec![ConfiguredRouteSummary {
                id: route.id.clone(),
                provider_id: "claude".to_owned(),
                model: route.model.clone(),
                hidden_models: Vec::new(),
                provider_name: "Claude",
                oauth_provider: Some(AuthProvider::Anthropic),
                allows_keyless: false,
                has_credential_metadata: true,
                supports_effort: false,
            }],
            provider_config_unavailable: false,
        }
    }

    #[tokio::test]
    async fn one_reading_is_shared_goes_stale_and_is_reread_after_a_reset() {
        let root = tempfile::tempdir().unwrap();
        let provider = Arc::new(Limits::default());
        let store = hull_store::Store::open(root.path().join("store.sqlite")).unwrap();
        let (route, registration) = crate::tests::test_route_and_provider(provider.clone());
        let runtime = Runtime::new(
            store,
            root.path().join("artifacts"),
            vec![route.clone()],
            vec![registration],
        )
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(signed_in(&route))
            .unwrap();
        let window = UsageWindow {
            name: "5-hour".to_owned(),
            remaining: 18,
            resets_at: Some(Timestamp::now()),
        };
        *provider.next.lock().unwrap() = Some(PlanUsage {
            plan: None,
            windows: vec![window],
        });
        tokio::time::pause();

        let (first, second) = tokio::join!(
            runtime.plan_usage(CancellationToken::new()),
            runtime.plan_usage(CancellationToken::new())
        );
        assert_eq!(first, second);
        assert_eq!(provider.reads.load(Ordering::SeqCst), 1);
        assert!(first[0].problem.is_none());

        // The window has reset, so the next read comes early; it fails and keeps the old figures.
        tokio::time::advance(RESET_RETRY).await;
        let stale = runtime.plan_usage(CancellationToken::new()).await;
        assert_eq!(provider.reads.load(Ordering::SeqCst), 2);
        assert_eq!(stale[0].usage, first[0].usage);
        assert!(stale[0].problem.is_some());

        // A failure waits out the full age before the provider is asked again.
        tokio::time::advance(RESET_RETRY).await;
        runtime.plan_usage(CancellationToken::new()).await;
        assert_eq!(provider.reads.load(Ordering::SeqCst), 2);
    }
}
