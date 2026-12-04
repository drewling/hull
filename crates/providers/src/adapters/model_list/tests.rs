use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

fn read_request(socket: &mut std::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = socket.read(&mut chunk).unwrap();
        assert!(count > 0, "request ended before headers");
        bytes.extend_from_slice(&chunk[..count]);
    }
    String::from_utf8(bytes).unwrap()
}

fn fixture(pages: Vec<(&'static str, &'static str)>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (path, body) in pages {
            let (mut socket, _) = listener.accept().unwrap();
            let request = read_request(&mut socket);
            assert!(request.starts_with(path), "unexpected request: {request}");
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (endpoint, server)
}

#[tokio::test]
async fn codex_catalog_uses_account_and_preserves_provider_models() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!(
        "http://{}/codex/models?client_version=0.166.0",
        listener.local_addr().unwrap()
    );
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket).to_ascii_lowercase();
        assert!(request.starts_with("get /codex/models?client_version=0.166.0 "));
        assert!(request.contains("chatgpt-account-id: fixture-account\r\n"));
        assert!(request.contains("authorization: bearer "));
        let body = r#"{"models":[{"slug":"gpt-new","display_name":"New","context_window":128000,"supported_reasoning_levels":[{"effort":"minimal"},{"effort":"xhigh"}]},{"id":"gpt-other"},{"slug":"gpt-hidden","visibility":"hidden"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"fixture-account"}}"#);
    let secret = Secret::new(format!("fixture.{payload}.signature"));
    let result = list_codex_models(
        &Client::new(),
        &endpoint,
        &secret,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(result.models.len(), 3);
    assert_eq!(result.source_host.as_deref(), Some("127.0.0.1"));
    assert_eq!(result.http_status, Some(200));
    assert_eq!(result.models[0].id, "gpt-new");
    assert_eq!(result.models[0].display_name.as_deref(), Some("New"));
    assert_eq!(result.models[0].context_window_tokens, Some(128000));
    assert_eq!(result.models[1].id, "gpt-other");
    assert_eq!(result.models[2].id, "gpt-hidden");
    assert_eq!(result.models[0].supported_efforts, ["minimal", "xhigh"]);
}

#[tokio::test]
async fn codex_catalog_reports_missing_account_before_network() {
    let secret = Secret::new("not-a-jwt".to_owned());
    let result = list_codex_models(
        &Client::new(),
        "http://127.0.0.1:1/models",
        &secret,
        &CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        result,
        Err(ProviderError::CodexAccountUnavailable)
    ));
}

#[tokio::test]
async fn codex_catalog_preserves_quota_status() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/codex/models", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&mut socket);
        write!(
            socket,
            "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"fixture-account"}}"#);
    let secret = Secret::new(format!("fixture.{payload}.signature"));
    let result = list_codex_models(
        &Client::new(),
        &endpoint,
        &secret,
        &CancellationToken::new(),
    )
    .await;
    server.join().unwrap();
    assert!(matches!(
        result,
        Err(ProviderError::HttpResponse { status: 429, .. })
    ));
}

#[test]
fn provider_model_keeps_reported_names_limits_and_exact_prices() {
    let model = parse_model(&serde_json::json!({
        "id": "vendor/new-model", "name": "New Model",
        "top_provider": {"context_length": 200000, "max_completion_tokens": 8000},
        "pricing": {"prompt": "0.00000015", "completion": "0.0000006", "input_cache_read": "-1"}
    }))
    .unwrap();
    assert_eq!(model.display_name.as_deref(), Some("New Model"));
    assert_eq!(model.context_window_tokens, Some(200000));
    assert_eq!(model.max_output_tokens, Some(8000));
    let pricing = model.pricing.unwrap();
    assert_eq!(pricing.input.as_deref(), Some("0.00000015"));
    assert_eq!(pricing.output.as_deref(), Some("0.0000006"));
    assert_eq!(pricing.cache_read, None);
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
async fn openrouter_lists_the_models_available_to_the_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        assert!(request.starts_with("GET /v1/models "));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-key\r\n")
        );
        let body = r#"{"data":[{"id":"a/one","name":"Model One","context_length":64000,"pricing":{"prompt":"0.00000015"}},{"id":"b/two"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        Some(&Secret::new("fixture-key")),
        true,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        result
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["a/one", "b/two"]
    );
    let first = result.models.first().unwrap();
    assert_eq!(first.display_name.as_deref(), Some("Model One"));
    assert_eq!(first.context_window_tokens, Some(64000));
    assert_eq!(
        first.pricing.as_ref().unwrap().input.as_deref(),
        Some("0.00000015")
    );
    assert_eq!(result.completeness, ModelListCompleteness::Complete);
}

#[tokio::test]
async fn account_catalog_accepts_a_large_bounded_model_list() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        assert!(request.starts_with("GET /v1/models "));
        let entries: Vec<_> = (0..1200).map(|index| serde_json::json!({"id":format!("vendor/model-{index}"),"description":"x".repeat(1000)})).collect();
        let body = serde_json::json!({"data":entries}).to_string();
        assert!(body.len() > 1024 * 1024);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("write catalog response");
    });
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        Some(&Secret::new("fixture-key")),
        true,
        &CancellationToken::new(),
    )
    .await;
    server.join().unwrap();
    assert_eq!(result.unwrap().models.len(), 1200);
}

#[tokio::test]
async fn catalog_response_budget_applies_across_pages() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for page in 1..=2 {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            let next = if page == 1 {
                serde_json::json!("/v1/models?offset=1")
            } else {
                serde_json::Value::Null
            };
            let body = serde_json::json!({"data":[{"id":"vendor/model", "description":"x".repeat(9 * 1024 * 1024)}], "links":{"next":next}}).to_string();
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).unwrap();
            if page == 1 {
                socket.write_all(body.as_bytes()).unwrap();
            }
        }
    });
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(ProviderError::ModelCatalogLimit)));
}

#[tokio::test]
async fn compatible_models_use_provider_creation_order_across_pages() {
    let (endpoint, server) = fixture(vec![
        (
            "GET /v1/models ",
            r#"{"data":[{"id":"old","created":1}],"has_more":true,"last_id":"old"}"#,
        ),
        (
            "GET /v1/models?after=old ",
            r#"{"data":[{"id":"new","created":3},{"id":"middle","created":2}],"has_more":false}"#,
        ),
    ]);
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        result
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["new", "middle", "old"]
    );
}

#[tokio::test]
async fn compatible_catalogs_keep_full_empty_and_cursor_responses() {
    let (endpoint, server) = fixture(vec![
        (
            "GET /v1/models ",
            r#"{"data":[{"id":"a","created":1},{"id":"b"}],"has_more":true,"last_id":"b"}"#,
        ),
        (
            "GET /v1/models?after=b ",
            r#"{"data":[{"id":"c","created":3}],"has_more":false}"#,
        ),
    ]);
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        result
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    assert_eq!(result.completeness, ModelListCompleteness::Complete);
    let (endpoint, server) = fixture(vec![("GET /v1/models ", r#"{"data":[]}"#)]);
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert!(result.models.is_empty());
    assert_eq!(result.completeness, ModelListCompleteness::Incomplete);
}

#[tokio::test]
async fn interrupted_catalog_reports_the_failed_page_instead_of_partial_success() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (status, body) in [
            (
                "200 OK",
                r#"{"data":[{"id":"a"}],"links":{"next":"/v1/models?offset=1"},"total_count":2}"#,
            ),
            ("401 Unauthorized", ""),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            write!(socket, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await;
    server.join().unwrap();
    assert!(matches!(
        result,
        Err(ProviderError::HttpResponse { status: 401, .. })
    ));
}

#[tokio::test]
async fn a_continuation_without_its_terminal_marker_is_rejected() {
    for (first, second) in [
        (
            r#"{"data":[{"id":"a"}],"links":{"next":"/v1/models?offset=1"}}"#,
            r#"{"data":[{"id":"b"}]}"#,
        ),
        (
            r#"{"data":[{"id":"a"}],"has_more":true,"last_id":"a"}"#,
            r#"{"data":[{"id":"b"}]}"#,
        ),
    ] {
        let (endpoint, server) = fixture(vec![
            ("GET /v1/models ", first),
            ("GET /v1/models?", second),
        ]);
        let result = list_compatible_models(
            &Client::new(),
            &endpoint,
            None,
            false,
            &CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        assert!(matches!(result, Err(ProviderError::Protocol)));
    }
}

#[tokio::test]
async fn oversized_catalog_fails_with_an_explicit_limit_instead_of_partial_models() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let entry = format!(r#"{{"id":"{}"}}"#, "a".repeat(512));
        let entries = std::iter::repeat_n(entry, 1000)
            .collect::<Vec<_>>()
            .join(",");
        for page in 1..=33 {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            let body =
                format!(r#"{{"data":[{entries}],"links":{{"next":"/v1/models?offset={page}"}}}}"#);
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        None,
        false,
        &CancellationToken::new(),
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(ProviderError::ModelCatalogLimit)));
}

#[tokio::test]
async fn authenticated_pagination_rejects_credential_queries_and_keeps_safe_cursors() {
    let secret = Secret::new("fixture-key");
    for body in [
        r#"{"data":[{"id":"model-a"}],"links":{"next":"/v1/models?api_key=fixture-key"}}"#,
        r#"{"data":[{"id":"fixture-key"}],"links":{"next":"/v1/models?after=fixture%2Dkey"}}"#,
        r#"{"data":[{"id":"Zml4dHVyZS1rZXk"}],"has_more":true,"last_id":"Zml4dHVyZS1rZXk"}"#,
        r#"{"data":[{"id":"model-a"}],"links":{"next":"/v1/models?offset=1&unknown=2"}}"#,
    ] {
        let (endpoint, server) = fixture(vec![("GET /v1/models ", body)]);
        let result = list_compatible_models(
            &Client::new(),
            &endpoint,
            Some(&secret),
            false,
            &CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        assert!(matches!(result, Err(ProviderError::Protocol)));
    }
    let (endpoint, server) = fixture(vec![
        (
            "GET /v1/models ",
            r#"{"data":[{"id":"vendor/model-a"}],"has_more":true,"last_id":"vendor/model-a"}"#,
        ),
        (
            "GET /v1/models?after=vendor%2Fmodel-a ",
            r#"{"data":[{"id":"vendor/model-b"}],"has_more":false}"#,
        ),
    ]);
    let result = list_compatible_models(
        &Client::new(),
        &endpoint,
        Some(&secret),
        false,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(result.models.len(), 2);
    assert_eq!(result.completeness, ModelListCompleteness::Complete);
}

#[tokio::test]
async fn malformed_or_unsafe_model_pages_fail_instead_of_hiding_models() {
    for body in [
        r#"{"data":[{"id":"valid"},{}]}"#,
        r#"{"data":[{"id":" "}]}"#,
        r#"{"data":[{"id":"a"}],"has_more":true}"#,
        r#"{"data":[{"id":"a"}],"links":{"next":"https://other.example/v1/models"}}"#,
    ] {
        let (endpoint, server) = fixture(vec![("GET /v1/models ", body)]);
        let result = list_compatible_models(
            &Client::new(),
            &endpoint,
            None,
            false,
            &CancellationToken::new(),
        )
        .await;
        server.join().unwrap();
        assert!(matches!(result, Err(ProviderError::Protocol)));
    }
}
