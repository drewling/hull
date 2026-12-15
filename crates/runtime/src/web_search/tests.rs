use super::{
    CooldownScope, DEFAULT_COOLDOWN, SearchFailure, WebSearchProvider, WebSearchTool,
    parse_results, retry_after, tool_schema,
};
use hull_core::{ContentHash, ToolSchema};
use hull_providers::{
    Provider, ProviderError, ProviderFuture, ProviderRequest, ProviderSearchResult, ProviderStream,
    Route,
};
use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

struct RefusingProvider;

impl Provider for RefusingProvider {
    fn native_web_search_provider(&self, _: &Route) -> Option<&'static str> {
        Some("refusing")
    }

    fn native_web_search(
        &self,
        _: &Route,
        _: &str,
        _: usize,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<Vec<ProviderSearchResult>, ProviderError>> {
        Box::pin(async { Err(ProviderError::Refused) })
    }

    fn stream(
        &self,
        _: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async { Err(ProviderError::Refused) })
    }
}

#[tokio::test]
async fn native_refusal_stops_search_before_fallback() {
    let schema = tool_schema();
    let tool = WebSearchTool {
        schema: ToolSchema {
            name: "web_search".into(),
            version: 1,
            schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
            schema,
        },
        client: reqwest::Client::builder().build(),
        data_dir: std::env::temp_dir(),
        cooldowns: Mutex::new(HashMap::new()),
    };
    let route = Route::new(
        "test".into(),
        "test".into(),
        "https://example.invalid",
        "test",
        None,
    );
    let native = crate::NativeSearchContext::new(Arc::new(RefusingProvider), route).unwrap();
    assert!(matches!(
        tool.search_routes("query", 8, &CancellationToken::new(), Some(&native))
            .await,
        Err(SearchFailure::Refused)
    ));
}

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
        data_dir: std::env::temp_dir(),
        cooldowns: Mutex::new(HashMap::new()),
    };
    let exa = CooldownScope::Provider("exa");
    tool.set_cooldown(exa.clone(), Duration::from_secs(7200))
        .await;
    let original = tool.cooldowns.lock().await[&exa].unwrap();
    tool.set_cooldown(exa.clone(), Duration::from_secs(60))
        .await;
    assert_eq!(tool.cooldowns.lock().await[&exa], Some(original));
    assert!(tool.is_cooling_down(&exa).await);
    tool.set_cooldown(exa.clone(), Duration::MAX).await;
    assert_eq!(tool.cooldowns.lock().await[&exa], None);
    tool.set_cooldown(exa, Duration::ZERO).await;
    assert!(tool.is_cooling_down(&CooldownScope::Provider("exa")).await);
    assert!(
        !tool
            .is_cooling_down(&CooldownScope::Provider("tavily"))
            .await
    );
}

#[tokio::test]
async fn a_project_exa_cooldown_does_not_block_other_projects_or_host_exa() {
    let scratch = tempfile::tempdir().unwrap();
    let tool = offline_tool(scratch.path());
    let project = hull_core::ProjectId::new();
    let original = CooldownScope::ProjectExa {
        project,
        credential: ContentHash::sha256(b"original key"),
    };
    let replacement = CooldownScope::ProjectExa {
        project,
        credential: ContentHash::sha256(b"replacement key"),
    };
    tool.set_cooldown(original.clone(), Duration::MAX).await;

    assert!(tool.is_cooling_down(&original).await);
    assert!(!tool.is_cooling_down(&replacement).await);
    assert!(
        !tool
            .is_cooling_down(&CooldownScope::ProjectExa {
                project: hull_core::ProjectId::new(),
                credential: ContentHash::sha256(b"original key"),
            })
            .await
    );
    assert!(!tool.is_cooling_down(&CooldownScope::Provider("exa")).await);
}

#[test]
fn firecrawl_and_parallel_results_normalize_and_drop_non_web_urls() {
    let firecrawl = parse_results(
        WebSearchProvider::Firecrawl,
        br#"{"success":true,"data":{"web":[{"title":"A","url":"https://a.example","description":"one"},{"url":"file:///etc/passwd"}]}}"#,
    )
    .unwrap();
    assert_eq!(firecrawl.len(), 1);
    assert_eq!(
        (firecrawl[0].snippet.as_deref(), firecrawl[0].provider),
        (Some("one"), "firecrawl")
    );
    let parallel = parse_results(
        WebSearchProvider::Parallel,
        br#"{"results":[{"url":"https://b.example","title":null,"excerpts":["x","y"]}]}"#,
    )
    .unwrap();
    assert_eq!(
        (parallel[0].title.as_str(), parallel[0].snippet.as_deref()),
        ("", Some("x y"))
    );
    assert!(parse_results(WebSearchProvider::Exa, b"not json").is_none());
}

#[test]
fn links_without_excerpts_remain_visible_in_mixed_and_link_only_results() {
    for excerpt in ["", "supporting text"] {
        let body = serde_json::json!({"results": [
            {"url":"https://a.example","content":"  "},
            {"url":"https://b.example","content":excerpt}
        ]});
        let results =
            parse_results(WebSearchProvider::Tavily, body.to_string().as_bytes()).unwrap();
        let links = serde_json::to_value(results).unwrap();
        assert_eq!(links[0]["url"], "https://a.example");
        assert_eq!(links[0].get("snippet"), Some(&serde_json::Value::Null));
        assert_eq!(links[1]["url"], "https://b.example");
        assert_eq!(
            links[1]["snippet"].as_str(),
            (!excerpt.is_empty()).then_some(excerpt)
        );
    }
}

fn offline_tool(data_dir: &std::path::Path) -> WebSearchTool {
    let schema = tool_schema();
    WebSearchTool {
        schema: ToolSchema {
            name: "web_search".into(),
            version: 1,
            schema_hash: ContentHash::sha256(schema.to_string().as_bytes()),
            schema,
        },
        // A dead local proxy makes every fallback request fail fast without touching the network.
        client: reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build(),
        data_dir: data_dir.to_owned(),
        cooldowns: Mutex::new(HashMap::new()),
    }
}

fn unlisted_model_route() -> Route {
    Route::new(
        "test".into(),
        "test".into(),
        "https://example.invalid",
        "model-absent-from-the-bundled-catalog",
        None,
    )
}

fn attempts(output: &super::SearchOutput) -> Vec<(&'static str, &'static str)> {
    output
        .attempts
        .iter()
        .map(|attempt| (attempt.provider, attempt.reason))
        .collect()
}

#[tokio::test]
async fn native_search_serves_a_model_absent_from_the_bundled_catalog() {
    let scratch = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        crate::testing::ScriptedProvider::new(Vec::new()).with_native_search(vec![
            ProviderSearchResult {
                title: "Native".into(),
                url: "https://example.com/native".into(),
                snippet: "found".into(),
            },
        ]),
    );
    let native = crate::NativeSearchContext::new(provider, unlisted_model_route()).unwrap();
    let output = offline_tool(scratch.path())
        .search_routes("query", 8, &CancellationToken::new(), Some(&native))
        .await
        .ok()
        .unwrap();
    assert_eq!(output.status, "success");
    assert_eq!(output.results.len(), 1);
    assert_eq!(output.results[0].provider, "scripted-native");
    assert!(output.attempts.is_empty());
}

#[tokio::test]
async fn failed_native_search_advances_to_the_next_route_and_reports_skips() {
    let scratch = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        crate::testing::ScriptedProvider::new(Vec::new())
            .with_native_search_error(ProviderError::UnsupportedCapability),
    );
    let native = crate::NativeSearchContext::new(provider, unlisted_model_route()).unwrap();
    let output = offline_tool(scratch.path())
        .search_routes("query", 8, &CancellationToken::new(), Some(&native))
        .await
        .ok()
        .unwrap();
    assert_eq!(output.status, "unavailable");
    let tried = attempts(&output);
    assert_eq!(tried[0], ("scripted-native", "native_search_unsupported"));
    assert!(tried.contains(&("firecrawl", "provider_unavailable")));
    // Unconfigured keyed providers are reported as skipped, never as failed attempts.
    if std::env::var_os("EXA_API_KEY").is_none() {
        assert!(tried.contains(&("exa", "no_key")));
    }
}

#[tokio::test]
async fn rejected_native_request_is_named_for_the_seat() {
    let scratch = tempfile::tempdir().unwrap();
    let provider = Arc::new(
        crate::testing::ScriptedProvider::new(Vec::new())
            .with_native_search_error(ProviderError::InvalidRequest),
    );
    let native = crate::NativeSearchContext::new(provider, unlisted_model_route()).unwrap();
    let output = offline_tool(scratch.path())
        .search_routes("query", 8, &CancellationToken::new(), Some(&native))
        .await
        .ok()
        .unwrap();
    assert_eq!(
        attempts(&output)[0],
        ("scripted-native", "request_rejected")
    );
    assert!(
        output
            .message
            .as_deref()
            .unwrap()
            .starts_with("scripted-native rejected the search request.")
    );
}

#[tokio::test]
async fn a_named_project_key_never_falls_back_to_global_search() {
    use hull_core::{ProjectId, ToolCall, ToolCallId, ToolOutcome};
    let scratch = tempfile::tempdir().unwrap();
    let tool = offline_tool(scratch.path());
    for (project, expected) in [
        (None, "project_required"),
        (Some(ProjectId::new()), "project_key_missing"),
    ] {
        let call = ToolCall::new(
            ToolCallId::new(),
            "web_search",
            serde_json::json!({"query":"hello","project_key":"research"}),
        )
        .unwrap();
        let result = tool
            .invoke_search(project, call, CancellationToken::new(), None)
            .await
            .unwrap();
        assert!(matches!(result, ToolOutcome::Error {code, ..} if code == expected));
    }
}
