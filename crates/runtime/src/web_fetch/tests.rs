use super::{AddressResolver, FetchFailure, fetch, parse_url, redact_url};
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
};
use tokio_util::sync::CancellationToken;
use url::Url;

#[test]
fn conversion_failures_explain_the_cause_without_exposing_content() {
    let url = Url::parse("https://example.test/").unwrap();
    let deeply_nested = format!("{}secret{}", "<div>".repeat(300), "</div>".repeat(300));
    let deep = super::render_content("text/html", deeply_nested.as_bytes(), &url).unwrap_err();
    assert!(deep.message.contains("nesting safety limit"));
    assert!(!deep.message.contains("secret"));
    let empty = super::render_content("text/html", b"<html></html>", &url).unwrap_err();
    assert!(empty.message.contains("readable article"));
    assert!(
        FetchFailure::render_worker_failed()
            .message
            .contains("worker failed")
    );
}

struct RecordingResolver {
    answers: Vec<Vec<SocketAddr>>,
    urls: Mutex<Vec<String>>,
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

#[tokio::test]
async fn fetch_returns_readable_content_without_exposing_query_secrets() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"hello\":\"Hull\"}").await.unwrap();
    });
    let url = Url::parse(&format!(
        "http://127.0.0.1:{}/?token=secret",
        address.port()
    ))
    .unwrap();
    let output = fetch(&url, 0, &resolver_for(address), &CancellationToken::new())
        .await
        .unwrap();
    server.await.unwrap();
    // JSON APIs (HN Algolia, GitHub) come back as their raw text.
    assert!(output.markdown.contains(r#"{"hello":"Hull"}"#));
    assert!(!output.original_url.contains("secret"));
    assert!(!output.final_url.contains("secret"));
}

#[tokio::test]
async fn fetch_pins_connections_to_the_validated_dns_addresses() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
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
            Ipv4Addr::new(127, 0, 0, 2).into(),
            address.port(),
        )]],
        urls: Mutex::new(Vec::new()),
    };
    let url = Url::parse(&format!("http://localhost:{}/start", address.port())).unwrap();
    let result = super::fetch_with_deadline(
        &url,
        0,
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
        "../../tests/fixtures/web/non-text-content-type.json"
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
    let error = fetch(&url, 0, &resolver, &CancellationToken::new())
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
        0,
        &resolver_for(address),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(error.code, "http_error");
    assert_eq!(
        error.message,
        "The page returned HTTP 503 Service Unavailable."
    );
}

#[tokio::test]
async fn fetch_stops_a_public_to_loopback_redirect_before_the_second_request() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/web/redirect-private-301.json"
    ))
    .unwrap();
    let fixture_target = fixture["requests"][0]["response"]["headers"]["location"]
        .as_str()
        .unwrap();
    assert!(fixture_target.starts_with("http://127.0.0.1:"));
    let expected_original = fixture["expected"]["original_url"].as_str().unwrap();
    let expected_stopped = fixture["expected"]["stopped_url"].as_str().unwrap();
    let expected_reason = fixture["expected"]["reason"].as_str().unwrap();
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
    let error = super::fetch_with_sender(&url, 0, &resolver, &CancellationToken::new(), send)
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
