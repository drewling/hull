use super::{
    AddressResolver, FetchFailure, fetch, parse_url, redact_url, render_content, truncate_utf8,
};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, SocketAddr},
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
        "http://start.test:{}/private-start-path?token=first-secret",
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
async fn same_origin_redirect_uses_each_pinned_resolution_without_ambient_headers() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        for index in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let connected_local = stream.local_addr().unwrap();
            let mut request = Vec::new();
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
            seen_tx
                .send((
                    connected_local,
                    String::from_utf8_lossy(&request).into_owned(),
                ))
                .unwrap();
            if index == 0 {
                stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next?token=second-secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            } else {
                let body = "<html><body><h1>Readable page</h1><p>Page text</p></body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        }
    });
    let resolver = RecordingResolver {
        answers: vec![vec![address], vec![address]],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!(
        "http://article.test:{}/start?token=first-secret",
        address.port()
    ))
    .unwrap();
    let output = fetch(&url, &resolver, &CancellationToken::new())
        .await
        .unwrap();
    server.await.unwrap();
    let first = seen_rx.recv().await.unwrap();
    let second = seen_rx.recv().await.unwrap();
    assert_eq!(first.0, address);
    assert_eq!(second.0, address);
    assert!(first.1.to_ascii_lowercase().contains("host: article.test:"));
    assert!(
        second
            .1
            .to_ascii_lowercase()
            .contains("host: article.test:")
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
    assert_eq!(output.redirects.len(), 1);
    assert_eq!(output.redirects[0].url, redact_url(&url));
    assert_eq!(
        output.redirects[0].destination_origin,
        format!("http://article.test:{}", address.port())
    );
}

#[tokio::test]
async fn changed_local_dns_address_stops_before_a_second_connection() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request).await.unwrap();
        stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next?token=second-secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
    });
    let resolver = RecordingResolver {
        answers: vec![
            vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                address.port(),
            )],
            vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)),
                address.port(),
            )],
        ],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!("http://article.test:{}/start", address.port())).unwrap();
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        fetch(&url, &resolver, &CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "redirect_stopped");
    assert!(
        error
            .message
            .contains("Stopped destination: http://article.test:")
    );
    assert!(error.message.contains(&format!(
        "Redirects: 302>http://article.test:{}",
        address.port()
    )));
    assert!(!error.message.contains("Followed:"));
    assert!(!error.message.contains("second-secret"));
    assert_eq!(resolver.urls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn redirect_loop_stops_before_repeating_the_request() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../missions/hull-v2/slices/03-web-search/fixtures/redirect-loop.json"
    ))
    .unwrap();
    let expected_requests =
        usize::try_from(fixture["expected"]["requests_made"].as_u64().unwrap()).unwrap();
    let requests = fixture["requests"].as_array().unwrap();
    let first_path = Url::parse(requests[0]["url"].as_str().unwrap())
        .unwrap()
        .path()
        .to_owned();
    let locations = requests
        .iter()
        .map(|request| {
            request["response"]["headers"]["location"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for location in locations {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            let response = format!(
                "HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let resolver = RecordingResolver {
        answers: vec![vec![address]],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!(
        "http://article.test:{}{first_path}",
        address.port()
    ))
    .unwrap();
    let error = fetch(&url, &resolver, &CancellationToken::new())
        .await
        .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "redirect_loop");
    assert_eq!(resolver.urls.lock().unwrap().len(), expected_requests);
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
    Url::parse(&format!("http://article.test:{}/start", address.port())).unwrap()
}

async fn read_request(stream: &mut tokio::net::TcpStream) {
    let mut request = Vec::new();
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
