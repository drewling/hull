//! Legacy HTTP+SSE client transport (protocol revision 2024-11-05): a long-lived `GET` event
//! stream carries server messages and the first `endpoint` event names the URL that client
//! messages are `POST`ed to.

use std::{io, time::Duration};

use futures_util::{Stream, StreamExt as _};
use http::{HeaderMap, HeaderName, HeaderValue, header};
use reqwest::Url;
use rmcp::{
    RoleClient,
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{
        auth::AuthorizationManager,
        worker::{Worker, WorkerContext, WorkerQuitReason, WorkerTransport},
    },
};

const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

type Events = std::pin::Pin<Box<dyn Stream<Item = io::Result<Vec<u8>>> + Send>>;

/// Request headers plus the stored sign-in, if any, for every request to one legacy server.
pub(crate) struct SseAuth {
    pub(crate) headers: HeaderMap,
    pub(crate) manager: Option<AuthorizationManager>,
}

impl SseAuth {
    async fn apply(&self, request: reqwest::RequestBuilder) -> io::Result<reqwest::RequestBuilder> {
        let mut request = request.headers(self.headers.clone());
        if let Some(manager) = &self.manager {
            let token = manager
                .get_access_token()
                .await
                .map_err(|_| io::Error::other("MCP sign-in token unavailable"))?;
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| io::Error::other("MCP sign-in token is not a header value"))?;
            value.set_sensitive(true);
            request = request.header(header::AUTHORIZATION, value);
        }
        Ok(request)
    }
}

pub(crate) fn headers(custom: impl IntoIterator<Item = (HeaderName, HeaderValue)>) -> HeaderMap {
    custom.into_iter().collect()
}

struct SseWorker {
    client: reqwest::Client,
    auth: SseAuth,
    post_url: Url,
    events: EventReader,
}

/// Opens the event stream and waits for the `endpoint` event. `Ok(None)` means the URL does not
/// speak legacy HTTP+SSE.
pub(crate) async fn connect(
    client: reqwest::Client,
    url: &str,
    auth: SseAuth,
) -> io::Result<Option<WorkerTransport<impl Worker<Role = RoleClient, Error = io::Error>>>> {
    let url = Url::parse(url).map_err(io::Error::other)?;
    let request = auth
        .apply(
            client
                .get(url.clone())
                .header(header::ACCEPT, "text/event-stream"),
        )
        .await?;
    let response = tokio::time::timeout(ENDPOINT_TIMEOUT, request.send())
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
        .map_err(io::Error::other)?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let is_stream = response.status().is_success()
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
    if !is_stream {
        return Ok(None);
    }
    let stream_url = response.url().clone();
    let mut events =
        EventReader::new(Box::pin(response.bytes_stream().map(|chunk| {
            chunk.map(|bytes| bytes.to_vec()).map_err(io::Error::other)
        })));
    let Event { name, data } = tokio::time::timeout(ENDPOINT_TIMEOUT, events.next())
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
        .ok_or(io::ErrorKind::UnexpectedEof)??;
    if name != "endpoint" {
        return Ok(None);
    }
    // The server chooses where messages go, so it may only point back at its own origin.
    let post_url = stream_url.join(data.trim()).map_err(io::Error::other)?;
    if post_url.origin() != url.origin() {
        return Err(io::Error::other(
            "MCP endpoint event points to another origin",
        ));
    }
    Ok(Some(WorkerTransport::spawn(SseWorker {
        client,
        auth,
        post_url,
        events,
    })))
}

impl Worker for SseWorker {
    type Error = io::Error;
    type Role = RoleClient;

    fn err_closed() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "MCP event stream closed")
    }

    fn err_join(error: tokio::task::JoinError) -> io::Error {
        io::Error::other(error)
    }

    async fn run(
        self,
        mut context: WorkerContext<Self>,
    ) -> Result<(), WorkerQuitReason<io::Error>> {
        let Self {
            client,
            auth,
            post_url,
            mut events,
        } = self;
        let cancelled = context.cancellation_token.clone();
        loop {
            tokio::select! {
                () = cancelled.cancelled() => return Err(WorkerQuitReason::Cancelled),
                request = context.recv_from_handler() => {
                    let request = request?;
                    let sent = tokio::select! {
                        () = cancelled.cancelled() => return Err(WorkerQuitReason::Cancelled),
                        result = post(&client, &auth, &post_url, &request.message) => result,
                    };
                    // The caller learns the outcome; the stream itself stays up.
                    drop(request.responder.send(sent));
                }
                event = events.next() => match event {
                    None => return Err(WorkerQuitReason::TransportClosed),
                    Some(Err(error)) => {
                        return Err(WorkerQuitReason::fatal(error, "reading the MCP event stream"));
                    }
                    Some(Ok(Event { name, data })) if name == "message" => {
                        let message = serde_json::from_str::<RxJsonRpcMessage<RoleClient>>(&data)
                            .map_err(|error| {
                                WorkerQuitReason::fatal(io::Error::other(error), "decoding an MCP message")
                            })?;
                        context.send_to_handler(message).await?;
                    }
                    Some(Ok(_)) => {}
                },
            }
        }
    }
}

async fn post(
    client: &reqwest::Client,
    auth: &SseAuth,
    url: &Url,
    message: &TxJsonRpcMessage<RoleClient>,
) -> io::Result<()> {
    let request = client.post(url.clone()).json(message);
    let response = auth
        .apply(request)
        .await?
        .send()
        .await
        .map_err(io::Error::other)?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "MCP POST returned {}",
            response.status()
        )))
    }
}

struct Event {
    name: String,
    data: String,
}

/// Splits a byte stream into server-sent events.
struct EventReader {
    source: Events,
    chunk: std::vec::IntoIter<u8>,
    block: Vec<u8>,
    after_cr: bool,
}

impl EventReader {
    fn new(source: Events) -> Self {
        Self {
            source,
            chunk: Vec::new().into_iter(),
            block: Vec::new(),
            after_cr: false,
        }
    }

    async fn next(&mut self) -> Option<io::Result<Event>> {
        loop {
            for byte in self.chunk.by_ref() {
                // CR, LF and CRLF each end one line, even when CRLF spans two chunks.
                let was_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
                if was_cr && byte == b'\n' {
                    continue;
                }
                let byte = if self.after_cr { b'\n' } else { byte };
                if byte == b'\n' && (self.block.is_empty() || self.block.ends_with(b"\n")) {
                    let event = parse_event(&self.block);
                    self.block.clear();
                    if let Some(event) = event {
                        return Some(Ok(event));
                    }
                } else if self.block.len() == MAX_EVENT_BYTES {
                    return Some(Err(io::Error::other("MCP event is too large")));
                } else {
                    self.block.push(byte);
                }
            }
            match self.source.next().await? {
                Ok(chunk) => self.chunk = chunk.into_iter(),
                Err(error) => return Some(Err(error)),
            }
        }
    }
}

fn parse_event(block: &[u8]) -> Option<Event> {
    let block = String::from_utf8_lossy(block);
    let mut name = String::new();
    let mut data: Vec<&str> = Vec::new();
    for line in block.lines() {
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => value.clone_into(&mut name),
            "data" => data.push(value),
            _ => {}
        }
    }
    if data.is_empty() {
        return None;
    }
    Some(Event {
        name: if name.is_empty() {
            "message".into()
        } else {
            name
        },
        data: data.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn events_split_across_chunks_with_either_line_ending() {
        let chunks = [
            "event: endpoint\r\ndata: /m",
            "essages?s=1\r",
            "\n\r\n: ping\r\r",
            "data: {}\ndata: x\n\n",
        ];
        let source = futures_util::stream::iter(chunks.map(|chunk| Ok(chunk.as_bytes().to_vec())));
        let mut reader = EventReader::new(Box::pin(source));
        let first = reader.next().await.unwrap().unwrap();
        assert_eq!(
            (first.name.as_str(), first.data.as_str()),
            ("endpoint", "/messages?s=1")
        );
        let second = reader.next().await.unwrap().unwrap();
        assert_eq!(
            (second.name.as_str(), second.data.as_str()),
            ("message", "{}\nx")
        );
        assert!(reader.next().await.is_none());
    }
}
