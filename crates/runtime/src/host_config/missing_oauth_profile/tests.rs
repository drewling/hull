use super::super::{host_provider_routes_path, load_host_provider_routes_with_siwc_policy};
use hull_core::{AttemptId, RunId};
use hull_providers::{Provider, ProviderError, ProviderRequest, Route};
use serde_json::json;
use std::fs;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn missing_oauth_metadata_fails_before_credentials_or_network() {
    for (provider, auth, endpoint, model) in [
        (
            "openai",
            "openai_siwc",
            "https://api.openai.com/v1",
            "gpt-6",
        ),
        (
            "anthropic",
            "anthropic_subscription_oauth",
            "https://api.anthropic.com",
            "claude-haiku-5-5",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            json!({
                "default_route": "main", "routes": [{"id":"main", "provider_id":"fixture",
                    "provider":provider, "auth":auth, "endpoint":endpoint, "model":model}]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":1,"profiles":{}}"#,
        )
        .unwrap();
        let routes = load_host_provider_routes_with_siwc_policy(directory.path(), true, |_| {
            panic!("missing metadata must not initialize credential manager")
        })
        .unwrap();
        let request = || {
            ProviderRequest::new(
                RunId::new(),
                AttemptId::new(),
                routes.routes[0].clone(),
                vec![],
                vec![],
                None,
            )
        };
        let adapter = &routes.providers[0].adapter;
        assert_eq!(
            adapter
                .oauth_session_expires_at(&routes.routes[0])
                .unwrap()
                .await
                .unwrap(),
            None
        );
        assert!(!routes.route_summaries[0].has_credential_metadata);
        let error = adapter
            .stream(request(), CancellationToken::new())
            .await
            .err()
            .unwrap();
        assert_eq!(error, ProviderError::MissingOAuthProfile);
        assert!(!error.to_string().contains("expired"));
        assert_eq!(
            adapter
                .stream(request(), CancellationToken::new())
                .await
                .err()
                .unwrap(),
            ProviderError::MissingOAuthProfile
        );
        assert_mismatch_and_cancellation(adapter.as_ref(), &routes.routes[0]).await;
        assert!(!directory.path().join("oauth-refresh-locks").exists());
    }
}

async fn assert_mismatch_and_cancellation(adapter: &dyn Provider, route: &Route) {
    let mut other_route = route.clone();
    other_route.id = hull_providers::RouteId::from("other");
    let mismatched = ProviderRequest::new(
        RunId::new(),
        AttemptId::new(),
        other_route,
        vec![],
        vec![],
        None,
    );
    assert_eq!(
        adapter
            .stream(mismatched, CancellationToken::new())
            .await
            .err()
            .unwrap(),
        ProviderError::InvalidRequest
    );
    let request = || {
        ProviderRequest::new(
            RunId::new(),
            AttemptId::new(),
            route.clone(),
            vec![],
            vec![],
            None,
        )
    };
    assert_eq!(
        adapter
            .count_input_tokens(request(), CancellationToken::new())
            .await
            .unwrap_err(),
        ProviderError::MissingOAuthProfile
    );
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    assert_eq!(
        adapter.stream(request(), cancellation).await.err().unwrap(),
        ProviderError::Cancelled
    );
}

#[test]
fn unreadable_or_invalid_metadata_is_not_a_missing_profile() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(host_provider_routes_path(directory.path()), r#"{"default_route":"main","routes":[{"id":"main","provider_id":"fixture","provider":"openai","auth":"openai_siwc","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#).unwrap();
    let path = directory.path().join("provider-auth.json");
    fs::write(&path, "PRIVATE INVALID CONTENT").unwrap();
    for is_directory in [false, true] {
        if is_directory {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
        }
        let result = load_host_provider_routes_with_siwc_policy(directory.path(), true, |_| {
            panic!("invalid metadata must not initialize credentials")
        });
        let error = result.err().unwrap();
        assert!(matches!(
            error,
            super::super::HostProviderConfigError::AuthMetadata(_)
        ));
        assert!(!error.to_string().contains("PRIVATE"));
        assert!(!error.to_string().contains("no saved sign-in"));
    }
}
