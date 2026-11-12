use super::{
    ProviderKind, RouteEntry, RouteFile, configured_connect_timeout,
    configured_stream_idle_timeout, valid_model_id,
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
