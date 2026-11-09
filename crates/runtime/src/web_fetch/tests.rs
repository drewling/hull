use super::{
    AddressResolver, FetchFailure, fetch, parse_url, redact_url, render_content, truncate_utf8,
};
use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use url::Url;

struct RecordingResolver {
    answers: Vec<Vec<SocketAddr>>,
    urls: Mutex<Vec<String>>,
}

struct FailingAfterFirstResolver {
    first_address: SocketAddr,
    urls: Mutex<Vec<String>>,
}

impl AddressResolver for FailingAfterFirstResolver {
    fn resolve<'a>(
        &'a self,
        url: &'a Url,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, FetchFailure>> + Send + 'a>> {
        let first_address = self.first_address;
        let url = url.to_string();
        Box::pin(async move {
            let mut urls = self.urls.lock().unwrap();
            let index = urls.len();
            urls.push(url);
            if index == 0 {
                Ok(vec![first_address])
            } else {
                Err(FetchFailure::address_unavailable())
            }
        })
    }
}

impl AddressResolver for RecordingResolver {
    fn resolve<'a>(
        &'a self,
        url: &'a Url,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, FetchFailure>> + Send + 'a>> {
        Box::pin(async move {
            let mut urls = self.urls.lock().unwrap();
            let index = urls.len();
            urls.push(url.to_string());
            Ok(self
                .answers
                .get(index)
                .or_else(|| self.answers.last())
                .cloned()
                .unwrap_or_default())
        })
    }
}

#[test]
fn only_accepts_http_urls_without_credentials_and_redacts_query_values() {
    assert!(parse_url("file:///etc/passwd").is_none());
    assert!(parse_url("https://user:pass@example.test/page").is_none());
    let url = parse_url("https://example.test/page?token=secret&x=1").unwrap();
    assert_eq!(
        redact_url(&url),
        "https://example.test/page?token=REDACTED&x=REDACTED"
    );
    let bare_secret = Url::parse("https://example.test/page?token").unwrap();
    assert_eq!(
        redact_url(&bare_secret),
        "https://example.test/page?REDACTED"
    );
}

#[test]
fn output_truncation_respects_utf8_and_body_limits_are_finite() {
    let (truncated, did_truncate) = truncate_utf8("a🦀b", 3);
    assert_eq!(truncated, "a");
    assert!(did_truncate);
}

#[test]
fn html_conversion_accepts_case_insensitive_doctype_only_in_the_prolog() {
    let documents = [
        (
            "<!doctype html><html><body>lowercase body</body></html>",
            "lowercase body",
        ),
        (
            "<!DoCtYpE html><html><body>mixed-case body</body></html>",
            "mixed-case body",
        ),
        (
            "<!-- leading comment --><!doctype html><html><body>comment body</body></html>",
            "comment body",
        ),
        (
            "\u{feff}\n<?xml version=\"1.0\"?>\n<!dOcTyPe\thtml><html><body>xml prelude body</body></html>",
            "xml prelude body",
        ),
        (
            "<!doctype\nhtml><html><body>newline separator body</body></html>",
            "newline separator body",
        ),
        ("<html><body>ordinary body</body></html>", "ordinary body"),
    ];
    for (document, expected) in documents {
        let rendered = render_content("text/html", document.as_bytes()).unwrap();
        assert!(rendered.contains(expected));
    }
}

#[test]
fn deeply_nested_page_does_not_abort_the_test_process() {
    const CHILD: &str = "HULL_WEB_FETCH_NESTING_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let nested = format!("{}text{}", "<div>".repeat(5_000), "</div>".repeat(5_000));
        assert_eq!(
            render_content("text/html", nested.as_bytes())
                .unwrap_err()
                .code,
            "conversion_failed"
        );
        return;
    }

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "deeply_nested_page_does_not_abort_the_test_process",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success(), "deep nesting child exited with {status}");
}

#[tokio::test]
async fn redirected_dns_failure_stops_without_sending_to_failed_destination() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request).await.unwrap();
        let location = format!(
            "http://failed.test:{}/private-next-path?token=next-secret",
            address.port()
        );
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        drop(stream);
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_ok()
    });
    let resolver = FailingAfterFirstResolver {
        first_address: address,
        urls: Mutex::new(Vec::new()),
    };
    let send_count = AtomicUsize::new(0);
    let sender = |client: &reqwest::Client,
                  url: &Url,
                  cancellation: &CancellationToken|
     -> super::SendFuture {
        send_count.fetch_add(1, Ordering::Relaxed);
        let client = client.clone();
        let url = url.clone();
        let cancellation = cancellation.clone();
        Box::pin(async move { super::send_get(&client, &url, &cancellation).await })
    };
    let url = Url::parse(&format!(
        "http://127.0.0.1:{}/private-start-path?token=first-secret",
        address.port()
    ))
    .unwrap();

    let error = super::fetch_with_sender(&url, &resolver, &CancellationToken::new(), sender)
        .await
        .unwrap_err();
    let second_request_reached_server = server.await.unwrap();
    let resolutions = resolver.urls.lock().unwrap();

    assert_eq!(error.code, "address_unavailable");
    assert!(!error.message.contains("secret"));
    assert_eq!(resolutions.len(), 2);
    assert!(resolutions[1].contains("failed.test"));
    assert_eq!(send_count.load(Ordering::Relaxed), 1);
    assert!(!second_request_reached_server);
}

#[tokio::test]
async fn local_redirect_can_change_origin_without_forwarding_ambient_headers() {
    let first_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let first_address = first_listener.local_addr().unwrap();
    let second_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let second_address = second_listener.local_addr().unwrap();
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (mut first_stream, _) = first_listener.accept().await.unwrap();
        let first_local = first_stream.local_addr().unwrap();
        let mut first_request = Vec::new();
        read_request_into(&mut first_stream, &mut first_request).await;
        seen_tx
            .send((
                first_local,
                String::from_utf8_lossy(&first_request).into_owned(),
            ))
            .unwrap();
        let location = format!(
            "http://127.0.0.1:{}/next?token=second-secret",
            second_address.port()
        );
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        first_stream.write_all(response.as_bytes()).await.unwrap();

        let (mut second_stream, _) = second_listener.accept().await.unwrap();
        let second_local = second_stream.local_addr().unwrap();
        let mut second_request = Vec::new();
        read_request_into(&mut second_stream, &mut second_request).await;
        seen_tx
            .send((
                second_local,
                String::from_utf8_lossy(&second_request).into_owned(),
            ))
            .unwrap();
        let body = "<html><body><h1>Readable page</h1><p>Page text</p></body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        second_stream.write_all(response.as_bytes()).await.unwrap();
    });
    let resolver = RecordingResolver {
        answers: vec![vec![first_address], vec![second_address]],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!(
        "http://127.0.0.1:{}/start?token=first-secret",
        first_address.port()
    ))
    .unwrap();
    let output = fetch(&url, &resolver, &CancellationToken::new())
        .await
        .unwrap();
    server.await.unwrap();
    let first = seen_rx.recv().await.unwrap();
    let second = seen_rx.recv().await.unwrap();
    assert_eq!(first.0, first_address);
    assert_eq!(second.0, second_address);
    assert!(
        first
            .1
            .to_ascii_lowercase()
            .contains(&format!("host: 127.0.0.1:{}", first_address.port()))
    );
    assert!(
        second
            .1
            .to_ascii_lowercase()
            .contains(&format!("host: 127.0.0.1:{}", second_address.port()))
    );
    for (_, request) in [&first, &second] {
        let lower = request.to_ascii_lowercase();
        assert!(!lower.contains("referer:"));
        assert!(!lower.contains("authorization:"));
        assert!(!lower.contains("cookie:"));
    }
    let resolutions = resolver.urls.lock().unwrap();
    assert_eq!(resolutions.len(), 2);
    assert!(resolutions[0].contains("first-secret"));
    assert!(resolutions[1].contains("second-secret"));
    assert!(output.markdown.contains("Readable page"));
    assert!(output.markdown.contains("untrusted"));
    assert!(!output.original_url.contains("first-secret"));
    assert!(!output.final_url.contains("second-secret"));
}

#[tokio::test]
async fn fetch_pins_connections_to_the_validated_dns_addresses() {
    let listener = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        match tokio::time::timeout(Duration::from_millis(250), listener.accept()).await {
            Ok(Ok((mut stream, _))) => {
                read_request(&mut stream).await;
                true
            }
            _ => false,
        }
    });
    let resolver = RecordingResolver {
        answers: vec![vec![SocketAddr::new(
            "93.184.216.34".parse().unwrap(),
            address.port(),
        )]],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!("http://localhost:{}/start", address.port())).unwrap();

    let result = super::fetch_with_deadline(
        &url,
        &resolver,
        &CancellationToken::new(),
        Duration::from_millis(100),
    )
    .await;

    assert!(result.is_err());
    assert!(!server.await.unwrap());
    assert_eq!(resolver.urls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn fetch_applies_fixture_content_type_and_http_error_outcomes() {
    let unsupported: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../missions/hull-v2/slices/03-web-search/fixtures/non-text-content-type.json"
    ))
    .unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope",
        unsupported["request"]["response"]["headers"]["content-type"]
            .as_str()
            .unwrap()
    );
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let resolver = resolver_for(address);
    let url = local_test_url(address);
    let error = fetch(&url, &resolver, &CancellationToken::new())
        .await
        .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "unsupported_content_type");

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
    });
    let error = fetch(
        &local_test_url(address),
        &resolver_for(address),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "http_error");
}

#[tokio::test]
async fn fetch_does_not_report_truncation_when_body_ends_exactly_at_limit() {
    let mut body = b"<div></div>".repeat(super::MAX_BODY_BYTES / "<div></div>".len());
    body.resize(super::MAX_BODY_BYTES, b' ');
    assert_eq!(body.len(), super::MAX_BODY_BYTES);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let header = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        stream.write_all(header).await.unwrap();
        for chunk in body.chunks(64 * 1024) {
            let prefix = format!("{:x}\r\n", chunk.len());
            if stream.write_all(prefix.as_bytes()).await.is_err()
                || stream.write_all(chunk).await.is_err()
                || stream.write_all(b"\r\n").await.is_err()
            {
                break;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
    });

    let result = fetch(
        &local_test_url(address),
        &resolver_for(address),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert!(!result.truncated);
    assert!(result.markdown.len() < super::MAX_OUTPUT_BYTES);
}

#[tokio::test]
async fn fetch_output_budget_truncates_a_twenty_thousand_token_fixture() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../missions/hull-v2/slices/03-web-search/fixtures/oversize-body.json"
    ))
    .unwrap();
    let expected = fixture["expected"]["truncated"].as_bool().unwrap();
    assert!(expected);
    assert!(
        fixture["expected"]["truncation_is_reported"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(
        fixture["expected"]["target"].as_str(),
        Some("near-20000-tokens")
    );
    let generator = &fixture["request"]["response"]["body_generator"];
    assert!(generator["estimated_tokens"].as_u64().unwrap() > 20_000);
    let repeated_text = generator["text"].as_str().unwrap();
    assert_ne!(repeated_text, "");
    let target_bytes = super::MAX_OUTPUT_BYTES + 1;
    let repeat_count = target_bytes.div_ceil(repeated_text.len());
    let body = repeated_text.repeat(repeat_count);
    assert!(body.len() > super::MAX_OUTPUT_BYTES);
    assert!(body.len() < super::MAX_BODY_BYTES);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let header = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        stream.write_all(header).await.unwrap();
        for chunk in body.as_bytes().chunks(64 * 1024) {
            let prefix = format!("{:x}\r\n", chunk.len());
            if stream.write_all(prefix.as_bytes()).await.is_err()
                || stream.write_all(chunk).await.is_err()
                || stream.write_all(b"\r\n").await.is_err()
            {
                break;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
    });
    let result = fetch(
        &local_test_url(address),
        &resolver_for(address),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(result.truncated, expected);
    assert!(result.markdown.len() <= super::MAX_OUTPUT_BYTES);
    assert!(result.markdown.contains(repeated_text));
}

#[tokio::test]
async fn fetch_exhausts_the_ten_redirect_hop_limit() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for index in 0..11 {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: /hop-{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                index + 1
            );
            if stream.write_all(response.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let error = fetch(
        &local_test_url(address),
        &resolver_for(address),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "redirect_limit");
}

#[tokio::test]
async fn fetch_stops_a_public_to_loopback_redirect_before_the_second_request() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../missions/hull-v2/slices/03-web-search/fixtures/redirect-private-301.json"
    ))
    .unwrap();
    let fixture_target = fixture["requests"][0]["response"]["headers"]["location"]
        .as_str()
        .unwrap();
    assert!(fixture_target.starts_with("http://127.0.0.1:"));
    let expected_original = fixture["expected"]["original_url"].as_str().unwrap();
    let expected_stopped = fixture["expected"]["stopped_url"].as_str().unwrap();
    let expected_reason = fixture["expected"]["reason"].as_str().unwrap();
    assert!(
        fixture["expected"]["query_secrets_redacted"]
            .as_bool()
            .unwrap()
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let expected_stopped =
        expected_stopped.replace("127.0.0.1:8080", &format!("127.0.0.1:{}", address.port()));
    let target = fixture_target.replace("127.0.0.1:8080", &format!("127.0.0.1:{}", address.port()));
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        let response = format!(
            "HTTP/1.1 301 Moved Permanently\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let resolver = RecordingResolver {
        answers: vec![
            vec![SocketAddr::new("93.184.216.34".parse().unwrap(), 443)],
            vec![address],
        ],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(fixture["requests"][0]["url"].as_str().unwrap()).unwrap();
    let send_count = AtomicUsize::new(0);
    let send =
        |_: &reqwest::Client, _: &Url, cancellation: &CancellationToken| -> super::SendFuture {
            send_count.fetch_add(1, Ordering::Relaxed);
            let local_url = format!("http://127.0.0.1:{}/first", address.port());
            let cancellation = cancellation.clone();
            Box::pin(async move {
                tokio::select! {
                    () = cancellation.cancelled() => Err(FetchFailure::cancelled()),
                    response = reqwest::Client::builder()
                        .redirect(reqwest::redirect::Policy::none())
                        .build()
                        .map_err(|_| FetchFailure::client_failed())?
                        .get(local_url)
                        .send() => response.map_err(|_| FetchFailure::request_failed()),
                }
            })
        };
    let error = super::fetch_with_sender(&url, &resolver, &CancellationToken::new(), send)
        .await
        .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "redirect_stopped");
    assert!(error.message.contains(expected_original));
    assert!(error.message.contains(&expected_stopped));
    assert!(error.message.contains(expected_reason));
    assert!(!error.message.contains("source-secret"));
    assert!(!error.message.contains("loopback-secret"));
    assert_eq!(
        send_count.load(Ordering::Relaxed),
        usize::try_from(fixture["expected"]["requests_made"].as_u64().unwrap()).unwrap()
    );
    assert_eq!(resolver.urls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn fetch_cancellation_interrupts_a_response_body() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nstart\r\n").await.unwrap();
        let _ = started_tx.send(());
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let cancellation = CancellationToken::new();
    let request = tokio::spawn({
        let cancellation = cancellation.clone();
        async move {
            fetch(
                &local_test_url(address),
                &resolver_for(address),
                &cancellation,
            )
            .await
        }
    });
    started_rx.await.unwrap();
    cancellation.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), request)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, "cancelled");
    server.abort();
}

#[tokio::test]
async fn fetch_overall_deadline_stops_a_slow_loopback_response() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            )
            .await;
    });
    let error = super::fetch_with_deadline(
        &local_test_url(address),
        &resolver_for(address),
        &CancellationToken::new(),
        Duration::from_millis(20),
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "deadline_exceeded");
}

fn resolver_for(address: SocketAddr) -> RecordingResolver {
    RecordingResolver {
        answers: vec![vec![address]],
        urls: Mutex::new(Vec::new()),
    }
}

fn local_test_url(address: SocketAddr) -> Url {
    Url::parse(&format!("http://127.0.0.1:{}/start", address.port())).unwrap()
}

async fn read_request(stream: &mut tokio::net::TcpStream) {
    let mut request = Vec::new();
    read_request_into(stream, &mut request).await;
}

async fn read_request_into(stream: &mut tokio::net::TcpStream, request: &mut Vec<u8>) {
    let mut chunk = [0; 1024];
    loop {
        let count = stream.read(&mut chunk).await.unwrap();
        if count == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..count]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
}
