use crate::{ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, tools::RuntimeTool};
use hull_core::{ContentBlock, ContentHash, ToolCall, ToolOutcome, ToolSchema};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const CONFIG_FILE: &str = "web-search.json";
const MAX_QUERY_BYTES: usize = 512;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_RESULT_COUNT: usize = 20;
const MAX_TITLE_BYTES: usize = 512;
const MAX_URL_BYTES: usize = 4 * 1024;
const MAX_SNIPPET_BYTES: usize = 2_000;
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
const DEFAULT_COOLDOWN: Duration = Duration::from_secs(60);
const EXA_ENDPOINT: &str = "https://api.exa.ai/search";
const TAVILY_ENDPOINT: &str = "https://api.tavily.com/search";

const TOOL_SCHEMA: &str = r#"{
  "type":"object",
  "properties":{
    "query":{"type":"string","minLength":1,"maxLength":512},
    "max_results":{"type":"integer"}
  },
  "required":["query"],
  "additionalProperties":false
}"#;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
enum ProviderKind {
    Exa,
    Tavily,
}

impl ProviderKind {
    fn label(self) -> &'static str {
        match self {
            Self::Exa => "exa",
            Self::Tavily => "tavily",
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Exa => EXA_ENDPOINT,
            Self::Tavily => TAVILY_ENDPOINT,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchConfigFile {
    providers: Vec<SearchConfigEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchConfigEntry {
    provider: ProviderKind,
    api_key_env: String,
}

struct SearchProvider {
    kind: ProviderKind,
    key: Option<Arc<str>>,
    endpoint: String,
}

struct WebSearchTool {
    schema: ToolSchema,
    client: Client,
    providers: Vec<SearchProvider>,
    configuration_error: bool,
    cooldowns: Arc<Mutex<HashMap<ProviderKind, tokio::time::Instant>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArguments {
    query: String,
    max_results: Option<usize>,
}

#[derive(Deserialize)]
struct ExaResponse {
    #[serde(default)]
    results: Vec<ExaResult>,
}

#[derive(Deserialize)]
struct ExaResult {
    #[serde(default)]
    title: String,
    url: String,
    #[serde(default)]
    highlights: Vec<String>,
}

#[derive(Deserialize)]
struct TavilyResponse {
    #[serde(default)]
    results: Vec<TavilyResult>,
}

#[derive(Deserialize)]
struct TavilyResult {
    #[serde(default)]
    title: String,
    url: String,
    #[serde(default)]
    content: String,
}

#[derive(serde::Serialize)]
struct SearchResult {
    title: String,
    url: String,
    snippet: String,
    provider: &'static str,
}

#[derive(serde::Serialize)]
struct SearchAttempt {
    provider: &'static str,
    reason: &'static str,
}

#[derive(serde::Serialize)]
struct SearchOutput {
    query: String,
    status: &'static str,
    results: Vec<SearchResult>,
    attempts: Vec<SearchAttempt>,
}

impl WebSearchTool {
    fn from_data_dir(data_dir: &Path) -> Self {
        let (providers, configuration_error) = load_providers(data_dir);
        let schema_value: Value =
            serde_json::from_str(TOOL_SCHEMA).expect("the static web_search schema is valid JSON");
        let schema_hash = ContentHash::sha256(
            &serde_json::to_vec(&schema_value).expect("the static tool schema serializes"),
        );
        Self {
            schema: ToolSchema {
                name: "web_search".to_owned(),
                version: 1,
                schema: schema_value,
                schema_hash,
            },
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(8))
                .timeout(REQUEST_DEADLINE)
                .build()
                .expect("static web search HTTP client settings are valid"),
            providers,
            configuration_error,
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn search(
        &self,
        query: String,
        max_results: usize,
        cancellation: &CancellationToken,
    ) -> Result<SearchOutput, SearchFailure> {
        let operation = self.search_routes(&query, max_results, cancellation);
        tokio::select! {
            () = cancellation.cancelled() => Err(SearchFailure::Cancelled),
            result = tokio::time::timeout(REQUEST_DEADLINE, operation) => {
                result.unwrap_or(Err(SearchFailure::Deadline))
            }
        }
    }

    async fn search_routes(
        &self,
        query: &str,
        max_results: usize,
        cancellation: &CancellationToken,
    ) -> Result<SearchOutput, SearchFailure> {
        let mut attempts = Vec::new();
        let mut results = Vec::new();
        let mut usable = 0;

        for provider in &self.providers {
            if cancellation.is_cancelled() {
                return Err(SearchFailure::Cancelled);
            }
            let Some(key) = provider.key.as_deref() else {
                attempts.push(SearchAttempt {
                    provider: provider.kind.label(),
                    reason: "credential_unavailable",
                });
                continue;
            };
            if self.is_cooling_down(provider.kind).await {
                attempts.push(SearchAttempt {
                    provider: provider.kind.label(),
                    reason: "rate_limited_cooldown",
                });
                continue;
            }
            usable += 1;
            match self
                .search_provider(
                    provider.kind,
                    &provider.endpoint,
                    key,
                    query,
                    max_results,
                    cancellation,
                )
                .await
            {
                Ok(found) if found.is_empty() => attempts.push(SearchAttempt {
                    provider: provider.kind.label(),
                    reason: "empty_results",
                }),
                Ok(found) => {
                    results = found;
                    break;
                }
                Err(SearchFailure::RateLimited(delay)) => {
                    self.set_cooldown(provider.kind, delay).await;
                    attempts.push(SearchAttempt {
                        provider: provider.kind.label(),
                        reason: "rate_limited",
                    });
                }
                Err(SearchFailure::Cancelled) => return Err(SearchFailure::Cancelled),
                Err(SearchFailure::Deadline) => return Err(SearchFailure::Deadline),
                Err(SearchFailure::Unavailable) => attempts.push(SearchAttempt {
                    provider: provider.kind.label(),
                    reason: "provider_unavailable",
                }),
            }
        }

        let status = if !results.is_empty() {
            if attempts.is_empty() {
                "success"
            } else {
                "partial"
            }
        } else if usable == 0 && attempts.is_empty() {
            "unavailable"
        } else if usable == 0
            || attempts
                .iter()
                .all(|attempt| attempt.reason == "empty_results")
        {
            if attempts
                .iter()
                .any(|attempt| attempt.reason == "empty_results")
            {
                "empty"
            } else {
                "unavailable"
            }
        } else {
            "unavailable"
        };
        if self.configuration_error {
            attempts.push(SearchAttempt {
                provider: "configuration",
                reason: "configuration_invalid",
            });
        }
        Ok(SearchOutput {
            query: query.to_owned(),
            status,
            results,
            attempts,
        })
    }

    async fn search_provider(
        &self,
        provider: ProviderKind,
        endpoint: &str,
        key: &str,
        query: &str,
        max_results: usize,
        cancellation: &CancellationToken,
    ) -> Result<Vec<SearchResult>, SearchFailure> {
        let request = match provider {
            ProviderKind::Exa => self
                .client
                .post(endpoint)
                .header("x-api-key", key)
                .json(&json!({
                    "query": query,
                    "type": "auto",
                    "numResults": max_results,
                    "contents": {"highlights": true}
                })),
            ProviderKind::Tavily => self.client.post(endpoint).bearer_auth(key).json(&json!({
                "query": query,
                "search_depth": "basic",
                "max_results": max_results,
                "include_answer": false,
                "include_raw_content": false
            })),
        };
        let response = tokio::select! {
            () = cancellation.cancelled() => return Err(SearchFailure::Cancelled),
            result = request.send() => result.map_err(|_| SearchFailure::Unavailable)?,
        };
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(SearchFailure::RateLimited(retry_after(response.headers())));
        }
        if !response.status().is_success() {
            return Err(SearchFailure::Unavailable);
        }
        let body = bounded_body(response, cancellation).await?;
        match provider {
            ProviderKind::Exa => {
                let response: ExaResponse =
                    serde_json::from_slice(&body).map_err(|_| SearchFailure::Unavailable)?;
                Ok(response
                    .results
                    .into_iter()
                    .filter_map(|result| {
                        let snippet = result.highlights.join(" ");
                        normalized_result(&result.title, &result.url, &snippet, provider)
                    })
                    .take(max_results)
                    .collect())
            }
            ProviderKind::Tavily => {
                let response: TavilyResponse =
                    serde_json::from_slice(&body).map_err(|_| SearchFailure::Unavailable)?;
                Ok(response
                    .results
                    .into_iter()
                    .filter_map(|result| {
                        normalized_result(&result.title, &result.url, &result.content, provider)
                    })
                    .take(max_results)
                    .collect())
            }
        }
    }

    async fn is_cooling_down(&self, provider: ProviderKind) -> bool {
        self.cooldowns
            .lock()
            .await
            .get(&provider)
            .is_some_and(|until| *until > tokio::time::Instant::now())
    }

    async fn set_cooldown(&self, provider: ProviderKind, delay: Duration) {
        self.cooldowns
            .lock()
            .await
            .insert(provider, tokio::time::Instant::now() + delay);
    }
}

impl RuntimeTool for WebSearchTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let Ok(arguments) = serde_json::from_value::<SearchArguments>(call.arguments().clone())
            else {
                return Ok(tool_error(
                    "invalid_arguments",
                    "web_search requires a query and an optional result limit from 1 to 20.",
                ));
            };
            let query = arguments.query.trim();
            let max_results = arguments.max_results.unwrap_or(8);
            if query.is_empty()
                || query.len() > MAX_QUERY_BYTES
                || max_results == 0
                || max_results > MAX_RESULT_COUNT
            {
                return Ok(tool_error(
                    "invalid_arguments",
                    "web_search requires a nonempty query of at most 512 bytes and a result limit from 1 to 20.",
                ));
            }
            match self
                .search(query.to_owned(), max_results, &cancellation)
                .await
            {
                Ok(output) => match serde_json::to_string(&output) {
                    Ok(text) => Ok(ToolOutcome::Success {
                        content: vec![ContentBlock::Text { text }],
                    }),
                    Err(_) => Err(ToolFailure),
                },
                Err(SearchFailure::Cancelled) => Ok(ToolOutcome::Cancelled),
                Err(SearchFailure::Deadline) => Ok(tool_error(
                    "deadline_exceeded",
                    "Web search exceeded its time limit.",
                )),
                Err(SearchFailure::RateLimited(_)) => Err(ToolFailure),
                Err(SearchFailure::Unavailable) => Ok(tool_error(
                    "provider_unavailable",
                    "Configured web search providers are unavailable.",
                )),
            }
        })
    }
}

#[derive(Clone, Copy)]
enum SearchFailure {
    Cancelled,
    Deadline,
    RateLimited(Duration),
    Unavailable,
}

pub(crate) fn registration(data_dir: &Path) -> ToolRegistration {
    ToolRegistration::new(Arc::new(WebSearchTool::from_data_dir(data_dir)))
}

fn load_providers(data_dir: &Path) -> (Vec<SearchProvider>, bool) {
    let contents = match fs::read(data_dir.join(CONFIG_FILE)) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (
                providers_from_entries(vec![
                    SearchConfigEntry {
                        provider: ProviderKind::Exa,
                        api_key_env: "EXA_API_KEY".to_owned(),
                    },
                    SearchConfigEntry {
                        provider: ProviderKind::Tavily,
                        api_key_env: "TAVILY_API_KEY".to_owned(),
                    },
                ])
                .unwrap_or_default(),
                false,
            );
        }
        Err(_) => return (Vec::new(), true),
    };
    let parsed = serde_json::from_slice::<SearchConfigFile>(&contents);
    match parsed.and_then(|config| {
        if config.providers.len() > 2 {
            return Err(serde_json::Error::io(std::io::Error::other(
                "too many providers",
            )));
        }
        Ok(config.providers)
    }) {
        Ok(entries) => match providers_from_entries(entries) {
            Some(providers) => (providers, false),
            None => (Vec::new(), true),
        },
        Err(_) => (Vec::new(), true),
    }
}

fn providers_from_entries(entries: Vec<SearchConfigEntry>) -> Option<Vec<SearchProvider>> {
    let mut providers = Vec::with_capacity(entries.len());
    for entry in entries {
        if !valid_environment_name(&entry.api_key_env)
            || providers
                .iter()
                .any(|provider: &SearchProvider| provider.kind == entry.provider)
        {
            return None;
        }
        let key = env::var(&entry.api_key_env)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(Arc::<str>::from);
        providers.push(SearchProvider {
            kind: entry.provider,
            key,
            endpoint: entry.provider.endpoint().to_owned(),
        });
    }
    Some(providers)
}

fn valid_environment_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().enumerate().all(|(index, byte)| {
            byte == b'_' || byte.is_ascii_uppercase() || (index > 0 && byte.is_ascii_digit())
        })
}

fn normalized_result(
    title: &str,
    url: &str,
    snippet: &str,
    provider: ProviderKind,
) -> Option<SearchResult> {
    if title.len() > MAX_TITLE_BYTES || url.len() > MAX_URL_BYTES {
        return None;
    }
    let parsed_url = url::Url::parse(url).ok()?;
    if !matches!(parsed_url.scheme(), "http" | "https")
        || parsed_url.host_str().is_none()
        || !parsed_url.username().is_empty()
        || parsed_url.password().is_some()
    {
        return None;
    }
    Some(SearchResult {
        title: title.trim().to_owned(),
        url: url.to_owned(),
        snippet: truncate_utf8(snippet, MAX_SNIPPET_BYTES),
        provider: provider.label(),
    })
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    let mut end = value.len().min(max_bytes);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

async fn bounded_body(
    response: Response,
    cancellation: &CancellationToken,
) -> Result<Vec<u8>, SearchFailure> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    loop {
        let next = tokio::select! {
            () = cancellation.cancelled() => return Err(SearchFailure::Cancelled),
            chunk = futures_util::StreamExt::next(&mut stream) => chunk,
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|_| SearchFailure::Unavailable)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(SearchFailure::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    let Some(value) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
    else {
        return DEFAULT_COOLDOWN;
    };
    if let Ok(seconds) = value.parse::<u64>() {
        return Duration::from_secs(seconds.min(60 * 60));
    }
    if let Ok(when) = httpdate::parse_http_date(value) {
        return when
            .duration_since(SystemTime::now())
            .unwrap_or_default()
            .min(Duration::from_hours(1));
    }
    DEFAULT_COOLDOWN
}

fn tool_error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[test]
    fn result_normalization_rejects_unsafe_urls_and_bounds_text() {
        assert!(
            normalized_result("title", "file:///etc/passwd", "snippet", ProviderKind::Exa,)
                .is_none()
        );
        assert!(
            normalized_result(
                "title",
                "https://user:password@example.com/",
                "snippet",
                ProviderKind::Exa,
            )
            .is_none()
        );
        let result = normalized_result(
            "title",
            "https://example.com/",
            &"é".repeat(MAX_SNIPPET_BYTES),
            ProviderKind::Tavily,
        )
        .expect("public result URL is accepted");
        assert!(result.snippet.len() <= MAX_SNIPPET_BYTES);
        assert!(result.snippet.is_char_boundary(result.snippet.len()));
    }

    #[test]
    fn retry_after_accepts_seconds_and_defaults_invalid_values() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            HeaderValue::from_static("120"),
        );
        assert_eq!(retry_after(&headers), Duration::from_secs(120));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            HeaderValue::from_static("not-a-date"),
        );
        assert_eq!(retry_after(&headers), DEFAULT_COOLDOWN);
        headers.remove(reqwest::header::RETRY_AFTER);
        assert_eq!(retry_after(&headers), DEFAULT_COOLDOWN);
    }

    #[test]
    fn environment_references_are_names_not_arbitrary_configuration() {
        assert!(valid_environment_name("EXA_API_KEY"));
        assert!(!valid_environment_name("EXA-API-KEY"));
        assert!(!valid_environment_name("api_key"));
        assert!(!valid_environment_name(""));
    }

    #[tokio::test]
    async fn empty_search_routes_return_an_explicit_empty_outcome() {
        let (endpoint, server) = loopback_responses(2, StatusCode::OK, r#"{"results":[]}"#).await;
        let tool = test_tool(&endpoint, vec![ProviderKind::Exa, ProviderKind::Tavily]);
        let output = tool
            .search("bounded query".to_owned(), 8, &CancellationToken::new())
            .await
            .unwrap_or_else(|_| panic!("empty provider responses should be represented"));
        server.await.expect("loopback server task completes");

        assert_eq!(
            output.status,
            "empty",
            "unexpected empty-search outcome: {}",
            serde_json::to_string(&output).expect("search outcome serializes")
        );
        assert!(output.results.is_empty());
        assert_eq!(
            output
                .attempts
                .iter()
                .map(|attempt| (attempt.provider, attempt.reason))
                .collect::<Vec<_>>(),
            [("exa", "empty_results"), ("tavily", "empty_results")]
        );
    }

    #[tokio::test]
    async fn exhausted_search_routes_return_unavailable_without_wire_details() {
        let (endpoint, server) = loopback_responses(
            2,
            StatusCode::SERVICE_UNAVAILABLE,
            r#"{"error":"private upstream detail"}"#,
        )
        .await;
        let tool = test_tool(&endpoint, vec![ProviderKind::Exa, ProviderKind::Tavily]);
        let output = tool
            .search("bounded query".to_owned(), 8, &CancellationToken::new())
            .await
            .unwrap_or_else(|_| panic!("provider failures should be represented"));
        server.await.expect("loopback server task completes");

        let serialized = serde_json::to_string(&output).expect("search outcome serializes");
        assert_eq!(output.status, "unavailable");
        assert!(output.results.is_empty());
        assert_eq!(output.attempts.len(), 2);
        assert!(
            output
                .attempts
                .iter()
                .all(|attempt| attempt.reason == "provider_unavailable")
        );
        assert!(!serialized.contains("private upstream detail"));
        assert!(!serialized.contains("test-secret"));
    }

    #[tokio::test]
    async fn unsupported_native_provider_is_reported_as_configuration_unavailable() {
        let directory = tempfile::tempdir().expect("temporary data directory is available");
        fs::write(
            directory.path().join(CONFIG_FILE),
            r#"{"providers":[{"provider":"native","api_key_env":"EXA_API_KEY"}]}"#,
        )
        .expect("write unsupported provider configuration");
        let tool = WebSearchTool::from_data_dir(directory.path());
        let output = tool
            .search("bounded query".to_owned(), 8, &CancellationToken::new())
            .await
            .unwrap_or_else(|_| panic!("unsupported configuration should have a safe outcome"));

        assert_eq!(output.status, "unavailable");
        assert!(output.results.is_empty());
        assert_eq!(output.attempts.len(), 1);
        assert_eq!(output.attempts[0].provider, "configuration");
        assert_eq!(output.attempts[0].reason, "configuration_invalid");
    }

    fn test_tool(endpoint: &str, kinds: Vec<ProviderKind>) -> WebSearchTool {
        let schema_value: Value = serde_json::from_str(TOOL_SCHEMA).expect("static schema parses");
        let schema_hash = ContentHash::sha256(
            &serde_json::to_vec(&schema_value).expect("static schema serializes"),
        );
        WebSearchTool {
            schema: ToolSchema {
                name: "web_search".to_owned(),
                version: 1,
                schema: schema_value,
                schema_hash,
            },
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("test HTTP client builds"),
            providers: kinds
                .into_iter()
                .map(|kind| SearchProvider {
                    kind,
                    key: Some(Arc::from("test-secret")),
                    endpoint: endpoint.to_owned(),
                })
                .collect(),
            configuration_error: false,
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn loopback_responses(
        response_count: usize,
        status: StatusCode,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback search fixture");
        let address = listener.local_addr().expect("loopback address available");
        let server = tokio::spawn(async move {
            for _ in 0..response_count {
                let (mut stream, _) = listener.accept().await.expect("accept provider request");
                let mut request = Vec::new();
                let mut chunk = [0; 1024];
                let header_end = loop {
                    let read = stream
                        .read(&mut chunk)
                        .await
                        .expect("read provider request");
                    assert_ne!(read, 0, "provider request closes before its headers");
                    request.extend_from_slice(&chunk[..read]);
                    if let Some(header_end) =
                        request.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break header_end + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&request[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or_default();
                while request.len().saturating_sub(header_end) < content_length {
                    let read = stream.read(&mut chunk).await.expect("read request body");
                    assert_ne!(read, 0, "provider request closes before its body");
                    request.extend_from_slice(&chunk[..read]);
                }
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            status.as_u16(),
                            status.canonical_reason().unwrap_or("Status"),
                            body.len(),
                            body
                        )
                        .as_bytes(),
                    )
                    .await
                    .expect("write provider response");
                stream
                    .shutdown()
                    .await
                    .expect("close provider response cleanly");
            }
        });
        (format!("http://{address}/search"), server)
    }
}
