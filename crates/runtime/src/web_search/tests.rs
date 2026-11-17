use super::{DEFAULT_COOLDOWN, WebSearchTool, provider_rate_limit_delay, retry_after, tool_schema};
use hull_core::{ContentHash, ToolSchema};
use hull_providers::ProviderError;
use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::Mutex;

#[test]
fn retry_after_preserves_numeric_and_date_delays_and_defaults_invalid_values() {
    let mut headers = HeaderMap::new();
    assert_eq!(retry_after(&headers), DEFAULT_COOLDOWN);
    headers.insert(RETRY_AFTER, HeaderValue::from_static("7200"));
    assert_eq!(retry_after(&headers), Duration::from_secs(7200));
    headers.insert(
        RETRY_AFTER,
        HeaderValue::from_static("184467440737095516160000"),
    );
    assert_eq!(retry_after(&headers), Duration::MAX);
    headers.insert(RETRY_AFTER, HeaderValue::from_static("invalid"));
    assert_eq!(retry_after(&headers), DEFAULT_COOLDOWN);
    let later = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(86_400));
    headers.insert(RETRY_AFTER, HeaderValue::from_str(&later).unwrap());
    let delay = retry_after(&headers);
    assert!(delay > Duration::from_secs(3600) && delay <= Duration::from_secs(86_400));
    headers.insert(
        RETRY_AFTER,
        HeaderValue::from_static("Sun, 06 Nov 1994 08:49:37 GMT"),
    );
    assert_eq!(retry_after(&headers), Duration::ZERO);
}

#[test]
fn native_search_keeps_reported_delay_and_defaults_missing_delay() {
    assert_eq!(
        provider_rate_limit_delay(&ProviderError::RateLimited {
            retry_after: Some(Duration::from_secs(7200))
        }),
        Some(Duration::from_secs(7200))
    );
    assert_eq!(
        provider_rate_limit_delay(&ProviderError::RateLimited { retry_after: None }),
        Some(DEFAULT_COOLDOWN)
    );
}

#[tokio::test]
async fn cooldown_keeps_the_latest_deadline_and_unrepresentable_deadlines_stay_blocked() {
    let schema = tool_schema();
    let tool = WebSearchTool {
        schema: ToolSchema {
            name: "web_search".into(),
            version: 1,
            schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
            schema,
        },
        client: reqwest::Client::builder().build(),
        providers: Vec::new(),
        configuration_error: false,
        cooldowns: Arc::new(Mutex::new(HashMap::new())),
    };
    tool.set_cooldown("exa", Duration::from_secs(7200)).await;
    let original = tool.cooldowns.lock().await["exa"].unwrap();
    tool.set_cooldown("exa", Duration::from_secs(60)).await;
    assert_eq!(tool.cooldowns.lock().await["exa"], Some(original));
    assert!(tool.is_cooling_down("exa").await);
    tool.set_cooldown("exa", Duration::MAX).await;
    assert_eq!(tool.cooldowns.lock().await["exa"], None);
    tool.set_cooldown("exa", Duration::ZERO).await;
    assert!(tool.is_cooling_down("exa").await);
    assert!(!tool.is_cooling_down("tavily").await);
}
