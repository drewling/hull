use super::{CONFIG_FILE, ProviderKind, SearchProvider, WebSearchTool, parse_duckduckgo_results};
use crate::{
    NativeSearchContext, ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode,
    ToolRegistration, cli,
};
use futures_util::stream;
use hull_core::{
    CommandId, ContentBlock, DeliveryPolicy, ProjectId, ProviderCallId, SeatId, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderSearchResult,
    ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_store::Store;
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    fs,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    headers: String,
    body: String,
}

async fn serve_responses(listener: TcpListener, responses: Vec<HttpResponse>) -> Vec<String> {
    let mut requests = Vec::with_capacity(responses.len());
    for response in responses {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("loopback request arrived before deadline")
            .expect("loopback listener accepted a connection");
        let request = read_request(&mut stream).await;
        let wire = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n{}\r\n{}",
            response.status,
            response.reason,
            response.body.len(),
            response.content_type,
            response.headers,
            response.body
        );
        stream.write_all(wire.as_bytes()).await.unwrap();
        requests.push(request);
    }
    requests
}

async fn read_request(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 2048];
    let header_end = loop {
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("loopback request read before deadline")
            .expect("loopback request read succeeds");
        assert_ne!(count, 0, "loopback client closed before sending headers");
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(offset) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break offset + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while bytes.len() < header_end + content_length {
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("loopback request body read before deadline")
            .expect("loopback request body read succeeds");
        assert_ne!(count, 0, "loopback client closed before sending its body");
        bytes.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn response(status: u16, reason: &'static str, headers: &str, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        reason,
        content_type: "application/json",
        headers: headers.to_owned(),
        body: body.to_owned(),
    }
}

fn rate_limit_response(fixture: &Value, headers: &str) -> HttpResponse {
    assert_eq!(fixture["reason"].as_str(), Some("Too Many Requests"));
    response(
        u16::try_from(fixture["status"].as_u64().unwrap()).unwrap(),
        "Too Many Requests",
        headers,
        fixture["body"].as_str().unwrap(),
    )
}

fn fixture_request_count(expected: &Value) -> usize {
    usize::try_from(expected["requests_made"].as_u64().unwrap()).unwrap()
}

fn html_response(body: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        reason: "OK",
        content_type: "text/html; charset=utf-8",
        headers: String::new(),
        body: body.to_owned(),
    }
}

fn search_provider(kind: ProviderKind, key: &str, endpoint: String) -> SearchProvider {
    SearchProvider {
        kind,
        key: Some(Arc::from(key)),
        endpoint,
    }
}

fn loopback_search_tool(providers: Vec<SearchProvider>) -> WebSearchTool {
    let mut tool = WebSearchTool::with_providers(providers, false);
    tool.duckduckgo_endpoint = "http://127.0.0.1:0/html/".to_owned();
    tool.client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build();
    assert!(tool.client.is_ok());
    tool
}

#[path = "acceptance/native_search.rs"]
mod native_search;
#[path = "acceptance/route_fallback.rs"]
mod route_fallback;
#[path = "acceptance/source_answer.rs"]
mod source_answer;
