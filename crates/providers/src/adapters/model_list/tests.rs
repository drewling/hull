use super::*;
use crate::adapters::tests::http::{ok, reply, serve, serve_with};

async fn compatible(
    endpoint: &str,
    secret: Option<&Secret>,
) -> Result<ProviderModelList, ProviderError> {
    let cancellation = CancellationToken::new();
    list_compatible_models(&Client::new(), endpoint, secret, false, &cancellation).await
}

/// Lists a compatible catalog whose pages are `bodies`.
async fn pages(
    secret: Option<&Secret>,
    bodies: &[&str],
) -> (Result<ProviderModelList, ProviderError>, Vec<String>) {
    let (endpoint, server) = serve(bodies.iter().map(|body| ok(body)).collect());
    let result = compatible(&format!("{endpoint}/v1"), secret).await;
    (result, server.join().unwrap())
}

#[tokio::test]
async fn codex_catalog_uses_account_and_excludes_hidden_models() {
    let body = r#"{"models":[{"slug":"gpt-6.3-astra","display_name":"Astra","context_window":272000,"max_context_window":1050000,"input_modalities":["text","image"],"supported_reasoning_levels":[{"effort":"minimal"},{"effort":"xhigh"}]},{"id":"gpt-other","context_window":128000,"max_context_window":0},{"slug":"gpt-hidden","visibility":"hidden"}]}"#;
    let (endpoint, server) = serve(vec![ok(body)]);
    let endpoint = format!("{endpoint}/codex/models?client_version=0.166.0");
    let secret = Secret::new("opaque-access-token".to_owned());
    let result = list_codex_models(
        &Client::new(),
        &endpoint,
        &secret,
        Some("fixture-account"),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let request = server.join().unwrap().remove(0).to_ascii_lowercase();
    assert!(request.starts_with("get /codex/models?client_version=0.166.0 "));
    assert!(request.contains("chatgpt-account-id: fixture-account\r\n"));
    assert!(request.contains("authorization: bearer "));
    assert_eq!(result.models.len(), 2);
    assert_eq!(result.source_host.as_deref(), Some("127.0.0.1"));
    assert_eq!(result.http_status, Some(200));
    assert_eq!(result.models[0].id, "gpt-6.3-astra");
    assert_eq!(result.models[0].display_name.as_deref(), Some("Astra"));
    // `context_window` is the current default tier. The signed-in account's maximum is the
    // limit Hull can safely use for this route.
    assert_eq!(result.models[0].context_window_tokens, Some(1_050_000));
    assert_eq!(result.models[1].context_window_tokens, Some(128_000));
    assert_eq!(result.models[1].id, "gpt-other");
    assert_eq!(result.models[0].supported_efforts, ["minimal", "xhigh"]);
    assert_eq!(result.models[0].accepts_images, Some(true));
    assert_eq!(result.models[1].accepts_images, None);
    let openrouter =
        serde_json::json!({"id": "vendor/text", "architecture": {"input_modalities": ["text"]}});
    assert_eq!(
        parse_model(&openrouter).unwrap().accepts_images,
        Some(false)
    );
}

#[tokio::test]
async fn codex_catalog_reports_missing_account_before_network() {
    let secret = Secret::new("not-a-jwt".to_owned());
    let result = list_codex_models(
        &Client::new(),
        "http://127.0.0.1:1/models",
        &secret,
        None,
        &CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        result,
        Err(ProviderError::CodexAccountUnavailable)
    ));
}

#[test]
fn imprecise_numeric_prices_are_not_reported_as_exact() {
    let value: Value = serde_json::from_str(
        r#"{"id":"vendor/model","pricing":{"prompt":0.1234567890123456789,"completion":2,"input_cache_read":"0.1234567890123456789","input_cache_write":"-1e-999"}}"#,
    )
    .unwrap();
    let pricing = parse_model(&value).unwrap().pricing.unwrap();
    assert_eq!(pricing.input, None);
    assert_eq!(pricing.output.as_deref(), Some("2"));
    assert_eq!(pricing.cache_read.as_deref(), Some("0.1234567890123456789"));
    assert_eq!(pricing.cache_write, None);
}

#[tokio::test]
async fn catalog_byte_budget_applies_within_and_across_pages() {
    let next = |page| format!(r#""links":{{"next":"/v1/models?offset={page}"}}"#);
    // Two pages that together pass the budget, the second only by its declared length.
    let (endpoint, server) = serve_with(2, move |page, _| {
        let body = serde_json::json!({"data":[{"id":"vendor/model", "description":"x".repeat(9 * 1024 * 1024)}], "links":{"next":(page == 0).then_some("/v1/models?offset=1")}}).to_string();
        let reply = ok(&body);
        let sent = if page == 0 {
            reply.len()
        } else {
            reply.len() - body.len()
        };
        reply[..sent].to_owned()
    });
    let result = compatible(&format!("{endpoint}/v1"), None).await;
    server.join().unwrap();
    assert!(matches!(result, Err(ProviderError::ModelCatalogLimit)));

    // Many small entries over many pages.
    let entry = format!(r#"{{"id":"{}"}}"#, "a".repeat(512));
    let entries = vec![entry; 1000].join(",");
    let (endpoint, server) = serve_with(33, move |page, _| {
        ok(&format!(r#"{{"data":[{entries}],{}}}"#, next(page + 1)))
    });
    let result = compatible(&format!("{endpoint}/v1"), None).await;
    server.join().unwrap();
    assert!(matches!(result, Err(ProviderError::ModelCatalogLimit)));
}

#[tokio::test]
async fn compatible_catalogs_keep_full_empty_and_cursor_responses() {
    let (result, requests) = pages(
        None,
        &[
            r#"{"data":[{"id":"a","created":1},{"id":"b"}],"has_more":true,"last_id":"b"}"#,
            r#"{"data":[{"id":"c","created":3}],"has_more":false}"#,
        ],
    )
    .await;
    assert!(requests[1].starts_with("GET /v1/models?after=b "));
    let result = result.unwrap();
    let ids: Vec<_> = result
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b", "c"]);
    assert_eq!(result.completeness, ModelListCompleteness::Complete);
    let result = pages(None, &[r#"{"data":[]}"#]).await.0.unwrap();
    assert!(result.models.is_empty());
    assert_eq!(result.completeness, ModelListCompleteness::Incomplete);
}

#[tokio::test]
async fn interrupted_catalog_reports_the_failed_page_instead_of_partial_success() {
    let first = r#"{"data":[{"id":"a"}],"links":{"next":"/v1/models?offset=1"},"total_count":2}"#;
    let (endpoint, server) = serve(vec![ok(first), reply("401 Unauthorized", "", "")]);
    let result = compatible(&format!("{endpoint}/v1"), None).await;
    server.join().unwrap();
    assert!(matches!(
        result,
        Err(ProviderError::HttpResponse { status: 401, .. })
    ));
}

#[tokio::test]
async fn unsafe_or_malformed_model_pages_fail_and_safe_cursors_are_kept() {
    let secret = Secret::new("fixture-key");
    for (keyed, body) in [
        (false, r#"{"data":[{"id":"valid"},{}]}"#),
        (false, r#"{"data":[{"id":" "}]}"#),
        (false, r#"{"data":[{"id":"a"}],"has_more":true}"#),
        (
            false,
            r#"{"data":[{"id":"a"}],"links":{"next":"https://other.example/v1/models"}}"#,
        ),
        (
            true,
            r#"{"data":[{"id":"model-a"}],"links":{"next":"/v1/models?api_key=fixture-key"}}"#,
        ),
        (
            true,
            r#"{"data":[{"id":"fixture-key"}],"links":{"next":"/v1/models?after=fixture%2Dkey"}}"#,
        ),
        (
            true,
            r#"{"data":[{"id":"Zml4dHVyZS1rZXk"}],"has_more":true,"last_id":"Zml4dHVyZS1rZXk"}"#,
        ),
        (
            true,
            r#"{"data":[{"id":"model-a"}],"links":{"next":"/v1/models?offset=1&unknown=2"}}"#,
        ),
    ] {
        let (result, _) = pages(keyed.then_some(&secret), &[body]).await;
        assert!(matches!(result, Err(ProviderError::Protocol)), "{body}");
    }
    let (result, requests) = pages(
        Some(&secret),
        &[
            r#"{"data":[{"id":"vendor/model-a"}],"has_more":true,"last_id":"vendor/model-a"}"#,
            r#"{"data":[{"id":"vendor/model-b"}],"has_more":false}"#,
        ],
    )
    .await;
    assert!(requests[1].starts_with("GET /v1/models?after=vendor%2Fmodel-a "));
    let result = result.unwrap();
    assert_eq!(result.models.len(), 2);
    assert_eq!(result.completeness, ModelListCompleteness::Complete);
}

#[test]
fn effort_levels_are_listed_from_least_to_most_without_unsafe_or_duplicates() {
    let levels = [
        "",
        "max",
        "ultra",
        "low",
        "turbo",
        "low",
        "high",
        "ultra",
        "\u{202e}high",
        "xhigh",
    ]
    .map(str::to_owned);
    assert_eq!(
        super::ordered_efforts(levels.into()),
        ["low", "high", "xhigh", "max", "ultra", "turbo"]
    );
}
