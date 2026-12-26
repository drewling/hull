use super::{ProviderKind, RouteEntry, RouteFile, valid_endpoint, valid_model_id};
use std::time::Duration;

/// Whether a route file whose default is `base` accepts these routes.
fn prepares(routes: Vec<serde_json::Value>) -> bool {
    let file = serde_json::json!({"default_route":"base","routes":routes});
    let mut file: RouteFile = serde_json::from_value(file).unwrap();
    file.prepare().is_ok()
}

#[test]
fn route_file_keeps_the_saved_seat_preference() {
    let file: RouteFile = serde_json::from_str(
        r#"{"default_route":"route","seat_preference":"deeper_reasoning","routes":[]}"#,
    )
    .unwrap();
    assert_eq!(file.seat_preference.as_deref(), Some("deeper_reasoning"));
}

#[test]
fn per_model_routes_saved_by_an_older_hull_are_not_read() {
    let base = serde_json::json!({"id":"base","provider_id":"openai-base","credential_ref":"key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"});
    let alias = serde_json::json!({"id":"alias","provider_id":"openai-alias","credential_ref":"key-ref","credential_route":"base","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol"});
    let mut file: RouteFile =
        serde_json::from_value(serde_json::json!({"default_route":"alias","routes":[base, alias]}))
            .unwrap();
    file.prepare().unwrap();
    assert_eq!(file.routes.len(), 1);
    assert_eq!(file.routes[0].id, "base");
}

#[test]
fn compatible_endpoints_require_https_or_local_http_with_a_port() {
    for endpoint in [
        "https://example.com/v1",
        "https://localhost",
        "http://localhost:1234/v1",
        "http://127.0.0.1:80",
        "http://127.0.0.1:65535/v1",
    ] {
        assert!(valid_endpoint(endpoint), "rejected {endpoint}");
    }
    for endpoint in [
        "http://example.com/v1",
        "http://localhost/v1",
        "http://localhost:/v1",
        "http://localhost:0/v1",
        "http://localhost:bad/v1",
        "https://user@example.com/v1",
        "https://example.com/v1?draft=1",
        "https://example.com/v1#draft",
        "https://example.com/a b",
        "https://example.com/v1\n",
    ] {
        assert!(!valid_endpoint(endpoint), "accepted {endpoint:?}");
    }
    let overlong = format!("https://example.com/{}", "a".repeat(2048));
    assert!(!valid_endpoint(&overlong));
}

#[test]
fn opaque_credential_references_are_unique_and_api_key_only() {
    let base = serde_json::json!({"id":"base","provider_id":"provider-base","credential_ref":"key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"});
    let duplicate = serde_json::json!({"id":"secondary","provider_id":"provider-secondary","credential_ref":"key-ref","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude-haiku-5-5"});
    let valid = serde_json::json!({"id":"secondary","provider_id":"provider-secondary","credential_ref":"other-key-ref","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude-haiku-5-5"});
    assert!(prepares(vec![base.clone(), valid]));
    assert!(!prepares(vec![base.clone(), duplicate]));
    let mut oauth = base;
    oauth["auth"] = "openai_siwc".into();
    assert!(!prepares(vec![oauth]));
}

#[test]
fn openrouter_model_ids_require_a_valid_namespace_model_and_variant() {
    let provider = ProviderKind::Openrouter;
    assert!(valid_model_id(
        provider,
        "nvidia/nemotron-3-ultra-550b-a55b:free"
    ));
    for invalid in [
        "model-without-namespace",
        "/model",
        "namespace/",
        "namespace/model:free:extra",
        "namespace/model/path",
        "namespace/model?query",
    ] {
        assert!(!valid_model_id(provider, invalid), "accepted {invalid}");
    }
}

#[test]
fn stream_idle_timeout_distinguishes_omitted_null_and_explicit_value() {
    const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
    let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
    assert_eq!(
        omitted.stream_idle_timeout().unwrap(),
        Some(Duration::from_mins(5))
    );
    let unmeasured: RouteEntry =
        serde_json::from_str(&ROUTE.replace("\"openai\"", "\"openrouter\"")).unwrap();
    assert_eq!(
        unmeasured.stream_idle_timeout().unwrap(),
        Some(Duration::from_mins(10))
    );

    let null: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":null}"))
            .unwrap();
    assert_eq!(null.stream_idle_timeout().unwrap(), None);

    let explicit: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":900}")).unwrap();
    assert_eq!(
        explicit.stream_idle_timeout().unwrap(),
        Some(Duration::from_mins(15))
    );
}
