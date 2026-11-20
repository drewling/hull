use super::{
    ProviderKind, RouteEntry, RouteFile, configured_connect_timeout,
    configured_stream_idle_timeout, valid_endpoint, valid_model_id,
};
use std::time::Duration;

#[test]
fn shared_credential_route_must_name_direct_matching_provider_and_auth() {
    let base = serde_json::json!({"id":"base","provider_id":"openai-base","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"});
    let alias = serde_json::json!({"id":"alias","provider_id":"openai-alias","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol","credential_route":"base"});
    let validate = |routes: Vec<serde_json::Value>| {
        let mut config: RouteFile =
            serde_json::from_value(serde_json::json!({"default_route":"base","routes":routes}))
                .unwrap();
        config.prepare().is_ok()
    };
    assert!(validate(vec![base.clone(), alias.clone()]));
    let mut missing = alias.clone();
    missing["credential_route"] = "missing".into();
    assert!(!validate(vec![base.clone(), missing]));
    let mut self_reference = alias.clone();
    self_reference["credential_route"] = "alias".into();
    assert!(!validate(vec![base.clone(), self_reference]));
    let mut different_provider = alias.clone();
    different_provider["provider"] = "anthropic".into();
    assert!(!validate(vec![base.clone(), different_provider]));
    let mut different_endpoint = alias.clone();
    different_endpoint["endpoint"] = "https://other.example/v1".into();
    assert!(!validate(vec![base.clone(), different_endpoint]));
    let mut different_auth = alias.clone();
    different_auth["auth"] = "openai_siwc".into();
    assert!(!validate(vec![base.clone(), different_auth]));
    let mut chained = base.clone();
    chained["credential_route"] = "alias".into();
    assert!(!validate(vec![chained, alias]));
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
fn keychain_credential_reference_can_be_shared_only_by_a_direct_alias() {
    let base = serde_json::json!({"id":"base","provider_id":"openai-base","credential_ref":"key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"});
    let alias = serde_json::json!({"id":"alias","provider_id":"openai-alias","credential_ref":"key-ref","credential_route":"base","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol"});
    let parse = |routes: Vec<serde_json::Value>| {
        let mut file: RouteFile =
            serde_json::from_value(serde_json::json!({"default_route":"base","routes":routes}))
                .unwrap();
        file.prepare().is_ok()
    };
    assert!(parse(vec![base.clone(), alias.clone()]));
    assert!(parse(vec![alias.clone(), base.clone()]));

    let mut missing_reference = alias.clone();
    missing_reference
        .as_object_mut()
        .unwrap()
        .remove("credential_ref");
    assert!(!parse(vec![base.clone(), missing_reference]));
    let mut other_reference = alias.clone();
    other_reference["credential_ref"] = "other-key-ref".into();
    assert!(!parse(vec![base.clone(), other_reference]));
    let mut unrelated = alias;
    unrelated
        .as_object_mut()
        .unwrap()
        .remove("credential_route");
    assert!(!parse(vec![base, unrelated]));
}

#[test]
fn opaque_credential_references_are_unique_and_api_key_only() {
    let base = serde_json::json!({"id":"base","provider_id":"provider-base","credential_ref":"key-ref","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"});
    let duplicate = serde_json::json!({"id":"secondary","provider_id":"provider-secondary","credential_ref":"key-ref","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude-haiku-5-5"});
    let valid = serde_json::json!({"id":"secondary","provider_id":"provider-secondary","credential_ref":"other-key-ref","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude-haiku-5-5"});
    let parse = |routes: Vec<serde_json::Value>| {
        let mut file: RouteFile =
            serde_json::from_value(serde_json::json!({"default_route":"base","routes":routes}))
                .unwrap();
        file.prepare().is_ok()
    };
    assert!(parse(vec![base.clone(), valid]));
    assert!(!parse(vec![base.clone(), duplicate]));
    let mut oauth = base;
    oauth["auth"] = "openai_siwc".into();
    assert!(!parse(vec![oauth]));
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
        configured_stream_idle_timeout(omitted.stream_idle_timeout_seconds).unwrap(),
        Some(Duration::from_secs(600))
    );

    let null: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":null}"))
            .unwrap();
    assert_eq!(
        configured_stream_idle_timeout(null.stream_idle_timeout_seconds).unwrap(),
        None
    );

    let explicit: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":900}")).unwrap();
    assert_eq!(
        configured_stream_idle_timeout(explicit.stream_idle_timeout_seconds).unwrap(),
        Some(Duration::from_mins(15))
    );
}

#[test]
fn connect_timeout_distinguishes_omitted_and_explicit_values() {
    const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
    let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
    assert_eq!(
        configured_connect_timeout(omitted.connect_timeout_seconds).unwrap(),
        Duration::from_secs(10)
    );

    let explicit: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"connect_timeout_seconds\":90}")).unwrap();
    assert_eq!(
        configured_connect_timeout(explicit.connect_timeout_seconds).unwrap(),
        Duration::from_secs(90)
    );
}
