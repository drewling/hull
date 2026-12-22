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
async fn codex_catalog_uses_account_and_excludes_hidden_models() {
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
        let body = r#"{"models":[{"slug":"gpt-6.3-astra","display_name":"Astra","context_window":272000,"max_context_window":1050000,"input_modalities":["text","image"],"supported_reasoning_levels":[{"effort":"minimal"},{"effort":"xhigh"}]},{"id":"gpt-other","context_window":128000,"max_context_window":0},{"slug":"gpt-hidden","visibility":"hidden"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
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
    server.join().unwrap();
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

#[test]
fn effort_levels_are_listed_from_least_to_most() {
    let levels = ["max", "high", "custom", "xhigh", "low"].map(str::to_owned);
    assert_eq!(
        super::ordered_efforts(levels.into()),
        ["low", "high", "xhigh", "max", "custom"]
    );
}

#[test]
fn effort_levels_exclude_unsafe_duplicates() {
    let levels = [
        "",
        "ultra",
        "low",
        "turbo",
        "low",
        "ultra",
        "\u{202e}high",
        "xhigh",
    ]
    .map(str::to_owned);
    assert_eq!(
        super::ordered_efforts(levels.into()),
        ["low", "xhigh", "ultra", "turbo"]
    );
}
