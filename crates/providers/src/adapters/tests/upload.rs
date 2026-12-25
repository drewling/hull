//! Large uploads over HTTP/2 on a real socket, with the client's ping settings.

use super::super::{client_builder, shared};
use bytes::Bytes;
use reqwest::Client;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio_tungstenite::tungstenite::http;
use tokio_util::sync::CancellationToken;

/// The stream window `api.anthropic.com` and `api.openai.com` give an upload.
const STREAM_WINDOW: u32 = 128 * 1024;

struct Server {
    address: SocketAddr,
    /// Requests that arrived, so a resend shows.
    requests: Arc<AtomicUsize>,
    /// Told when a whole body has arrived.
    read: mpsc::Receiver<usize>,
    /// Lets the server answer.
    reply: tokio::sync::mpsc::UnboundedSender<()>,
}

/// An HTTP/2 server, on its own thread and clock, that takes `bytes_per_second` off the socket.
fn server(bytes_per_second: Option<usize>, window: u32) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let behind = listener.local_addr().expect("address");
    let requests = Arc::new(AtomicUsize::new(0));
    let (read_sender, read) = mpsc::channel();
    let (reply, replies) = tokio::sync::mpsc::unbounded_channel::<()>();
    let replies = Arc::new(tokio::sync::Mutex::new(replies));
    let counted = Arc::clone(&requests);
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            while let Ok((socket, _)) = listener.accept().await {
                let (counted, read, replies) =
                    (counted.clone(), read_sender.clone(), replies.clone());
                tokio::spawn(async move {
                    let mut connection = h2::server::Builder::new()
                        .initial_window_size(window)
                        .initial_connection_window_size(1 << 30)
                        .handshake::<_, Bytes>(socket)
                        .await
                        .expect("handshake");
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        counted.fetch_add(1, Ordering::Relaxed);
                        let (read, replies) = (read.clone(), replies.clone());
                        tokio::spawn(async move {
                            let mut body = request.into_body();
                            let mut length = 0;
                            while let Some(Ok(chunk)) = body.data().await {
                                length += chunk.len();
                                body.flow_control()
                                    .release_capacity(chunk.len())
                                    .expect("release");
                            }
                            if !body.is_end_stream() {
                                return;
                            }
                            read.send(length).expect("told");
                            replies.lock().await.recv().await;
                            respond.send_response(http::Response::new(()), true).ok();
                        });
                    }
                });
            }
        });
    });
    Server {
        address: match bytes_per_second {
            Some(rate) => throttled(behind, rate),
            None => behind,
        },
        requests,
        read,
        reply,
    }
}

/// Passes connections on to `server`, reading what the client sends at `rate`.
fn throttled(server: SocketAddr, rate: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let upstream = TcpStream::connect(server).expect("connect");
            let (mut from, mut to) = (upstream.try_clone().expect("clone"), client);
            let mut back = to.try_clone().expect("clone");
            thread::spawn(move || std::io::copy(&mut from, &mut back));
            let mut upstream = upstream;
            thread::spawn(move || {
                let mut chunk = [0; 2048];
                let (started, mut taken) = (Instant::now(), 0);
                while let Ok(count @ 1..) = to.read(&mut chunk) {
                    if upstream.write_all(&chunk[..count]).is_err() {
                        break;
                    }
                    taken += count;
                    let due = Duration::from_secs_f64(taken as f64 / rate as f64);
                    thread::sleep(due.saturating_sub(started.elapsed()));
                }
            });
        }
    });
    address
}

/// The client as the adapters build it, speaking HTTP/2 without TLS.
fn client() -> Result<Client, crate::ProviderError> {
    let idle = Duration::from_secs(crate::route_config::MEASURED_STREAM_IDLE_TIMEOUT_SECONDS);
    client_builder(Duration::from_secs(5), Some(idle), None)
        .http2_prior_knowledge()
        .build()
        .map_err(shared::map_transport_error)
}

/// Uploads as the Claude adapter does.
fn upload(
    server: &Server,
    length: usize,
) -> tokio::task::JoinHandle<Result<reqwest::Response, crate::ProviderError>> {
    let request = client()
        .expect("client")
        .post(format!("http://{}", server.address));
    tokio::spawn(async move {
        let body = vec![b'x'; length];
        shared::send_upload(request, body, client, &CancellationToken::new()).await
    })
}

// Slower lines were measured on this server with 3 MB: 10 KB/s gets through, 8 KB/s is cut.
#[tokio::test]
async fn a_slow_steady_upload_completes_without_a_resend() {
    // Above the least the upload check accepts, for more than two of its windows.
    let server = server(Some(100_000), STREAM_WINDOW);
    server.reply.send(()).expect("server");
    let length = 1_200_000;

    let response = upload(&server, length).await.expect("task");

    assert!(response.expect("response").status().is_success());
    assert_eq!(server.read.try_recv(), Ok(length));
    assert_eq!(server.requests.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_minute_of_silence_after_the_upload_is_waited_out_and_not_resent() {
    let server = server(None, STREAM_WINDOW);
    let length = 1_000_000;
    let response = upload(&server, length);
    let read = server.read;
    let read = tokio::task::spawn_blocking(move || read.recv_timeout(Duration::from_secs(10)));
    assert_eq!(read.await.expect("wait"), Ok(length));

    // The client's clock jumps a second at a time, with real time between for the server, which
    // runs on its own clock, to answer pings.
    tokio::time::pause();
    for _ in 0..60 {
        tokio::time::advance(Duration::from_secs(1)).await;
        // A pending blocking task also stops the clock from jumping by itself.
        tokio::task::spawn_blocking(|| thread::sleep(Duration::from_millis(10)))
            .await
            .expect("sleep");
    }
    assert!(!response.is_finished(), "the silent request was cut off");
    tokio::time::resume();
    server.reply.send(()).expect("server");

    assert!(
        response
            .await
            .expect("task")
            .expect("response")
            .status()
            .is_success()
    );
    assert_eq!(server.requests.load(Ordering::Relaxed), 1);
}
