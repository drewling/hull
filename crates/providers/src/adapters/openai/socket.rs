//! The `ChatGPT` Responses WebSocket: one connection per conversation, sending only what is new.
//!
//! The server keeps the last response on the connection, so a follow-up names it and adds the new
//! items. Anything else, such as a restart, a summary, a rewind or a changed tool, model or
//! setting, sends the whole conversation again. A failed or stopped call drops its connection.

use std::{
    collections::{BTreeSet, HashMap},
    io,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::{Response, Upgraded};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::client::generate_key, http, protocol::Role},
};
use tokio_util::sync::CancellationToken;

use super::stream::TextPart;
use crate::adapters::Secret;
use crate::{ProviderError, adapters::shared};

#[derive(Debug, thiserror::Error)]
#[error("the provider closed the connection before replying")]
struct Closed;

type Socket = WebSocketStream<Counted>;
type Fingerprint = [u8; 32];

/// The server ends a connection after an hour, so an older one is not reused.
const MAX_AGE: Duration = Duration::from_secs(55 * 60);
/// As on HTTP/2: a quiet connection is pinged, and one that stays silent is dead.
const PING_AFTER: Duration = Duration::from_secs(5);
/// A connection between turns is read and pinged this often. Unread, it is closed within two
/// minutes and the next message sends the whole conversation again.
const IDLE_PING: Duration = Duration::from_secs(20);
const DEAD_AFTER: Duration = Duration::from_secs(15);
/// The WebSocket keeps room for the largest request it has sent, so after one this large it is
/// remade over the same connection rather than holding a copy of its images while it waits.
const LARGE_REQUEST_BYTES: usize = 256 * 1024;
/// The slowest line waited for while a request drains from the operating system's buffer, which
/// no ping can get past.
const SLOWEST_BYTES_PER_SECOND: u64 = 10_000;

/// The connection, counting the bytes it has accepted so a stuck send shows.
struct Counted {
    io: Upgraded,
    written: Arc<AtomicUsize>,
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(context, buffer)
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        // Winsock can accept an entire large frame in one send even when the peer
        // stops reading. Count transport progress in the same chunks as HTTP uploads.
        #[cfg(windows)]
        let buffer = &buffer[..buffer.len().min(shared::UPLOAD_CHUNK_BYTES)];
        let written = Pin::new(&mut self.io).poll_write(context, buffer);
        if let Poll::Ready(Ok(count)) = written {
            self.written.fetch_add(count, Ordering::Relaxed);
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(context)
    }
}

/// One request on the socket, borrowing the conversation so it is not copied to be sent.
#[derive(Serialize)]
struct Frame<'a> {
    #[serde(flatten)]
    settings: &'a Value,
    input: &'a [Value],
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_response_id: Option<&'a str>,
}

#[derive(Clone, Default)]
pub(super) struct Sockets(Arc<Mutex<HashMap<String, Idle>>>);

struct Idle {
    /// Gets the connection back from the task holding it, which returns `None` if it closed.
    stop: oneshot::Sender<()>,
    held: tokio::task::JoinHandle<Option<Socket>>,
    opened: Instant,
    account: Option<String>,
    previous: Previous,
}

/// Answers the server's pings and sends its own until the connection is wanted again.
async fn hold(
    mut socket: Socket,
    opened: Instant,
    mut stop: oneshot::Receiver<()>,
) -> Option<Socket> {
    let expired = tokio::time::sleep(MAX_AGE.saturating_sub(opened.elapsed()));
    tokio::pin!(expired);
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + IDLE_PING, IDLE_PING);
    tokio::select! {
        _ = &mut stop => Some(socket),
        () = &mut expired => None,
        result = async {
            loop {
                tokio::select! {
                    message = socket.next() => match message {
                        // Reading a ping queues its pong, which the flush sends.
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => socket.flush().await.ok()?,
                        _ => return None,
                    },
                    _ = ping.tick() => socket.send(Message::Ping(Default::default())).await.ok()?,
                }
            }
        } => result,
    }
}

/// What the connection already holds: the last request and the reply to it.
struct Previous {
    response_id: String,
    settings: Fingerprint,
    input: Vec<Fingerprint>,
    calls: BTreeSet<String>,
    text: String,
}

fn fingerprint(value: &Value) -> Fingerprint {
    Sha256::digest(value.to_string()).into()
}

/// The items after the ones the server has, or `None` to send everything.
fn new_items<'a>(
    previous: &Previous,
    settings: Fingerprint,
    input: &'a [Value],
) -> Option<&'a [Value]> {
    let known = previous.input.len();
    if previous.settings != settings
        || input.len() <= known
        || !input
            .iter()
            .zip(&previous.input)
            .all(|(item, seen)| fingerprint(item) == *seen)
    {
        return None;
    }
    let is_reply = |item: &Value| {
        matches!(item["type"].as_str(), Some("reasoning" | "function_call"))
            || item["role"] == "assistant"
    };
    let reply = input[known..]
        .iter()
        .take_while(|item| is_reply(item))
        .count();
    let (reply, new) = input[known..].split_at(reply);
    let calls = reply
        .iter()
        .filter(|item| item["type"] == "function_call")
        .filter_map(|item| item["call_id"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    let text = reply
        .iter()
        .filter(|item| item["role"] == "assistant")
        .filter_map(|item| item["content"].as_str())
        .collect::<String>();
    (calls == previous.calls
        && text == previous.text
        && !new.is_empty()
        && !new.iter().any(is_reply))
    .then_some(new)
}

/// Where and how to open a connection.
pub(super) struct Target<'a> {
    pub(super) client: &'a reqwest::Client,
    pub(super) url: &'a str,
    pub(super) secret: &'a Secret,
    pub(super) account: Option<String>,
    pub(super) key: &'a str,
    pub(super) idle_timeout: Option<Duration>,
}

impl Target<'_> {
    /// Opens a connection, giving up on a server that accepts it but never answers the upgrade.
    async fn connect(&self) -> Result<Socket, ProviderError> {
        tokio::time::timeout(self.idle_timeout.unwrap_or(MAX_AGE), self.upgrade())
            .await
            .map_err(|_| ProviderError::TimedOut { source: None })?
    }

    async fn upgrade(&self) -> Result<Socket, ProviderError> {
        let mut request = self
            .client
            .get(self.url)
            .bearer_auth(self.secret.expose())
            .header("connection", "upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", generate_key())
            .header("originator", "codex_cli_rs")
            .header("openai-beta", "responses_websockets=2026-02-06")
            .header("session_id", self.key);
        if let Some(account) = &self.account {
            request = request.header("chatgpt-account-id", account);
        }
        let cancellation = CancellationToken::new();
        let mut response = shared::send_cancellable(request, &cancellation).await?;
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            shared::checked_response(response, &cancellation, Some(self.secret.expose())).await?;
            return Err(ProviderError::Protocol);
        }
        shared::log_response_headers(&mut response, Some(self.secret.expose()));
        let upgraded = response
            .upgrade()
            .await
            .map_err(shared::map_transport_error)?;
        let io = Counted {
            io: upgraded,
            written: Arc::default(),
        };
        Ok(WebSocketStream::from_raw_socket(io, Role::Client, None).await)
    }
}

/// Sends the request and waits for the first event, as the HTTP path waits for its headers.
pub(super) async fn start(
    sockets: &Sockets,
    target: Target<'_>,
    mut body: Value,
    cancellation: &CancellationToken,
) -> Result<SocketEvents, ProviderError> {
    let Some(Value::Array(input)) = body.as_object_mut().and_then(|body| body.remove("input"))
    else {
        return Err(ProviderError::InvalidRequest);
    };
    let settings = fingerprint(&body);
    body["type"] = json!("response.create");
    let mut reuse = None;
    if let Some(idle) = sockets
        .take(target.key)
        .filter(|idle| idle.opened.elapsed() < MAX_AGE && idle.account == target.account)
    {
        // Dropping the sender also stops the holder, but this one wants the connection back.
        idle.stop.send(()).ok();
        if let Ok(Some(socket)) = idle.held.await {
            reuse = Some((socket, idle.opened, idle.previous));
        }
    }
    let started_at = Instant::now();
    let mut resent = false;
    loop {
        let reused = reuse.is_some();
        let (socket, opened, previous) = match reuse.take() {
            Some((socket, opened, previous)) => (socket, opened, Some(previous)),
            None => {
                let socket = cancellation
                    .run_until_cancelled(target.connect())
                    .await
                    .ok_or(ProviderError::Cancelled)??;
                (socket, Instant::now(), None)
            }
        };
        let new = previous
            .as_ref()
            .and_then(|previous| new_items(previous, settings, &input));
        let frame = serde_json::to_string(&Frame {
            settings: &body,
            input: new.unwrap_or(&input),
            previous_response_id: new
                .and(previous.as_ref())
                .map(|previous| previous.response_id.as_str()),
        })
        .map_err(|_| ProviderError::InvalidRequest)?;
        let sent_items = new.map_or(input.len(), <[Value]>::len);
        let upload_bytes = frame.len();
        let incremental = new.is_some();
        let mut events = SocketEvents {
            socket: Some(socket),
            sockets: sockets.clone(),
            key: target.key.to_owned(),
            opened,
            account: target.account.clone(),
            settings,
            input: input.iter().map(fingerprint).collect(),
            calls: BTreeSet::new(),
            text: String::new(),
            text_part: TextPart::default(),
            first: None,
            draining: Duration::ZERO,
            idle_timeout: target.idle_timeout,
            cancellation: cancellation.clone(),
        };
        // As on HTTP, a stuck send goes once more on a new connection and is then left to finish.
        // The server cannot have replied to a request it has not fully received.
        let first = match events.send(frame, !resent).await {
            Ok(true) => {
                tracing::info!(name: "hull.timing.provider_upload_finished",
                    protocol = "websocket",
                    upload_bytes,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "provider request handed to the connection"
                );
                events.read().await
            }
            Ok(false) => {
                resent = true;
                continue;
            }
            Err(error) => Err(error),
        };
        match first {
            // A connection left idle may have closed. Nothing has replied, so open another.
            // One that still answers pings has the request, so sending it again would pay twice.
            Err(error)
                if reused
                    && !matches!(
                        error,
                        ProviderError::Cancelled | ProviderError::TimedOut { .. }
                    ) =>
            {
                tracing::info!("provider socket was closed; opening a new one");
            }
            Ok(None) if reused => {}
            Ok(None) => return Err(ProviderError::connection_dropped(Closed)),
            Err(error) => return Err(error),
            Ok(Some(data)) => {
                let event = serde_json::from_str::<Value>(&data).unwrap_or_default();
                if event["type"] == "error" {
                    let code = event["error"]["code"].as_str().or(event["code"].as_str());
                    if (incremental || reused)
                        && matches!(
                            code,
                            Some(
                                "previous_response_not_found"
                                    | "websocket_connection_limit_reached"
                            )
                        )
                    {
                        continue;
                    }
                    reject(&event, cancellation, target.secret).await?;
                }
                tracing::info!(name: "hull.timing.provider_first_event",
                    protocol = "websocket",
                    reused_connection = reused,
                    sent_items,
                    total_items = input.len(),
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "provider first stream event received"
                );
                events.first = Some(data);
                return Ok(events);
            }
        }
    }
}

/// An error event that carries an HTTP status is judged like that HTTP response.
async fn reject(
    event: &Value,
    cancellation: &CancellationToken,
    secret: &Secret,
) -> Result<(), ProviderError> {
    let Some(status) = event["status"]
        .as_u64()
        .or(event["status_code"].as_u64())
        .and_then(|status| u16::try_from(status).ok())
        .filter(|status| *status >= 400)
    else {
        return Ok(());
    };
    let mut response = http::Response::builder().status(status);
    for (name, value) in event["headers"].as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            response = response.header(name, value);
        }
    }
    let response = response
        .body(event.to_string())
        .map_err(|_| ProviderError::Protocol)?;
    shared::checked_response(
        Response::from(response),
        cancellation,
        Some(secret.expose()),
    )
    .await?;
    Ok(())
}

impl Sockets {
    fn take(&self, key: &str) -> Option<Idle> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key)
    }

    fn keep(&self, key: String, idle: Idle) {
        let mut sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sockets.retain(|_, idle| idle.opened.elapsed() < MAX_AGE);
        sockets.insert(key, idle);
    }
}

/// One response's events. The connection returns to the pool only when the response completes.
pub(super) struct SocketEvents {
    socket: Option<Socket>,
    sockets: Sockets,
    key: String,
    opened: Instant,
    account: Option<String>,
    settings: Fingerprint,
    input: Vec<Fingerprint>,
    calls: BTreeSet<String>,
    text: String,
    text_part: TextPart,
    first: Option<String>,
    /// How much longer than usual the server may be quiet because the request is still on its
    /// way. A pong or an event shows it has arrived.
    draining: Duration,
    idle_timeout: Option<Duration>,
    cancellation: CancellationToken,
}

impl SocketEvents {
    pub(super) async fn next_data(&mut self) -> Result<Option<String>, ProviderError> {
        let data = match self.first.take() {
            Some(data) => data,
            None => match self.read().await? {
                Some(data) => data,
                None => return Ok(None),
            },
        };
        self.note(&data);
        Ok(Some(data))
    }

    fn note(&mut self, data: &str) {
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return;
        };
        match event["type"].as_str() {
            // One socket carries many requests, so the response ID stands for the request ID.
            Some("response.created") => {
                tracing::info!(name: "hull.timing.provider_response_created",
                    protocol = "websocket",
                    request_id = event["response"]["id"]
                        .as_str()
                        .filter(|id| shared::safe_provider_request_id(id, None)),
                    "provider response created"
                );
            }
            Some("response.output_text.delta") => {
                // As the reply reads, so the next request's copy of it matches.
                if self.text_part.starts_paragraph(&event) {
                    self.text.push_str("\n\n");
                }
                self.text
                    .push_str(event["delta"].as_str().unwrap_or_default());
            }
            Some("response.output_item.done") if event["item"]["type"] == "function_call" => {
                if let Some(call) = event["item"]["call_id"].as_str() {
                    self.calls.insert(call.to_owned());
                }
            }
            Some("response.completed") => {
                if let (Some(socket), Some(response_id)) =
                    (self.socket.take(), event["response"]["id"].as_str())
                {
                    let previous = Previous {
                        response_id: response_id.to_owned(),
                        settings: self.settings,
                        input: std::mem::take(&mut self.input),
                        calls: std::mem::take(&mut self.calls),
                        text: std::mem::take(&mut self.text),
                    };
                    let (stop, stopped) = oneshot::channel();
                    let idle = Idle {
                        stop,
                        held: tokio::spawn(hold(socket, self.opened, stopped)),
                        opened: self.opened,
                        account: self.account.take(),
                        previous,
                    };
                    self.sockets.keep(std::mem::take(&mut self.key), idle);
                }
            }
            Some("response.failed" | "response.incomplete" | "error") => self.socket = None,
            _ => {}
        }
    }

    /// Sends the request, or returns `false` if `check` is set and it stopped moving.
    async fn send(&mut self, text: String, check: bool) -> Result<bool, ProviderError> {
        let socket = self.socket.as_mut().ok_or(ProviderError::Protocol)?;
        let limit = self.idle_timeout.unwrap_or(MAX_AGE);
        let total = text.len();
        self.draining = Duration::from_secs(total as u64 / SLOWEST_BYTES_PER_SECOND);
        let written = Arc::clone(&socket.get_ref().written);
        let before = written.load(Ordering::Relaxed);
        let started_at = Instant::now();
        let send = tokio::time::timeout(limit, socket.send(Message::text(text)));
        let stuck = async {
            if check {
                shared::upload_stuck(total, || written.load(Ordering::Relaxed) - before).await
            } else {
                std::future::pending().await
            }
        };
        let sent = async {
            tokio::select! {
                sent = send => Ok(sent),
                taken = stuck => Err(taken),
            }
        };
        match self.cancellation.run_until_cancelled(sent).await {
            None => Err(ProviderError::Cancelled),
            Some(Err(taken)) => {
                tracing::warn!(
                    name: "hull.timing.provider_upload_resent",
                    protocol = "websocket",
                    upload_bytes = total,
                    taken_bytes = taken,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "provider upload stopped moving; sending again on a new connection"
                );
                self.socket = None;
                Ok(false)
            }
            Some(Ok(Err(_))) => Err(ProviderError::TimedOut { source: None }),
            Some(Ok(Ok(sent))) => {
                sent.map_err(ProviderError::connection_dropped)?;
                if total >= LARGE_REQUEST_BYTES
                    && let Some(socket) = self.socket.take()
                {
                    let io = socket.into_inner();
                    self.socket =
                        Some(WebSocketStream::from_raw_socket(io, Role::Client, None).await);
                }
                Ok(true)
            }
        }
    }

    /// The next event, or `None` once the response has ended or the connection has closed.
    async fn read(&mut self) -> Result<Option<String>, ProviderError> {
        let limit = self.idle_timeout.unwrap_or(MAX_AGE);
        let cancellation = self.cancellation.clone();
        let result = cancellation
            .run_until_cancelled(tokio::time::timeout(limit, self.read_with_pings()))
            .await;
        match result {
            None => {
                self.socket = None;
                Err(ProviderError::Cancelled)
            }
            Some(Err(_)) => {
                self.socket = None;
                Err(ProviderError::TimedOut { source: None })
            }
            Some(Ok(result)) => result,
        }
    }

    async fn read_with_pings(&mut self) -> Result<Option<String>, ProviderError> {
        let started_at = tokio::time::Instant::now();
        let mut heard_at = started_at;
        loop {
            let Some(socket) = self.socket.as_mut() else {
                return Ok(None);
            };
            let next = tokio::time::timeout(PING_AFTER, socket.next()).await;
            match next {
                Ok(Some(Ok(Message::Text(data)))) => {
                    self.draining = Duration::ZERO;
                    return Ok(Some(data.as_str().to_owned()));
                }
                Ok(None | Some(Ok(Message::Close(_)))) => self.socket = None,
                Ok(Some(Ok(message))) => {
                    heard_at = tokio::time::Instant::now();
                    // Our ping was queued behind the request, so the request has arrived.
                    if message.is_pong() {
                        self.draining = Duration::ZERO;
                    }
                }
                Ok(Some(Err(error))) => {
                    self.socket = None;
                    return Err(ProviderError::connection_dropped(error));
                }
                Err(_) => {
                    if heard_at.elapsed() >= DEAD_AFTER + self.draining {
                        self.socket = None;
                        return Err(ProviderError::connection_dropped(Closed));
                    }
                    if let Err(error) = socket.send(Message::Ping(Default::default())).await {
                        self.socket = None;
                        return Err(ProviderError::connection_dropped(error));
                    }
                }
            }
        }
    }
}
