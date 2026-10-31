use super::*;

struct OAuthUsageProvider {
    session_status_reads: Arc<AtomicUsize>,
}

impl Provider for OAuthUsageProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn oauth_rate_limit_window_kinds(&self, route: &Route) -> Option<Vec<RateLimitWindowKind>> {
        route
            .credential
            .as_ref()
            .map(|_| vec![RateLimitWindowKind::Requests, RateLimitWindowKind::Tokens])
    }

    fn oauth_session_expires_at(
        &self,
        route: &Route,
    ) -> Option<ProviderFuture<'_, Result<Option<u64>, ProviderError>>> {
        self.session_status_reads.fetch_add(1, Ordering::SeqCst);
        let signed_in = route
            .credential
            .as_ref()
            .is_some_and(|reference| reference.as_str() == "signed-in");
        Some(Box::pin(
            async move { Ok(signed_in.then_some(1_900_000_000)) },
        ))
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::RateLimitWindow(ProviderRateLimitWindow {
                    kind: RateLimitWindowKind::Requests,
                    used_fraction: Some(0.25),
                    resets_at_unix_seconds: Some(1_900_000_100),
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn usage_test_route(route_id: &str, credential: &str) -> Route {
    Route::new(
        RouteId::from(route_id),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "gpt-6-luna",
        Some(CredentialRef::from(credential)),
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming].into_iter().collect(),
        },
    )
}

#[tokio::test]
async fn oauth_usage_snapshot_never_reads_credentials_and_updates_observed_headers() {
    let root = tempfile::tempdir().unwrap();
    let provider_id = ProviderId::from("openai");
    let route = usage_test_route("signed-in", "signed-in");
    let routes = vec![route.clone()];
    let session_status_reads = Arc::new(AtomicUsize::new(0));
    let adapter = Arc::new(OAuthUsageProvider {
        session_status_reads: session_status_reads.clone(),
    });
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        routes,
        vec![ProviderRegistration {
            id: provider_id,
            name: "OpenAI".into(),
            adapter: adapter.clone(),
        }],
    )
    .unwrap();

    let before = runtime.provider_usage_snapshot().unwrap();
    assert_eq!(session_status_reads.load(Ordering::SeqCst), 0);
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].plan_name, None);
    assert_eq!(before[0].windows[0].label, "request rate limit");
    assert_eq!(before[0].windows[0].used_fraction, None);
    assert_eq!(before[0].windows[1].used_fraction, None);

    let result = runtime
        .run_provider(
            RunId::new(),
            AttemptId::new(),
            route,
            adapter,
            Vec::new(),
            Vec::new(),
            None,
            None,
            CancellationToken::new(),
            true,
            crate::blocked_run_continuity::ProviderDispatchContext::TestBypass,
            false,
        )
        .await;
    assert!(result.is_ok(), "provider turn should complete");

    let after = runtime.provider_usage_snapshot().unwrap();
    assert_eq!(session_status_reads.load(Ordering::SeqCst), 0);
    assert_eq!(after[0].windows[0].used_fraction, Some(0.25));
    assert_eq!(
        after[0].windows[0].resets_at_unix_seconds,
        Some(1_900_000_100)
    );
    assert_eq!(after[0].windows[1].used_fraction, None);
}
