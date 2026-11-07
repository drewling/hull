use std::{future::Future, io, sync::Arc, time::Duration};

use hull_core::{ContentHash, ProjectId};
use rmcp::{
    RoleClient,
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::Transport,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{Catalog, McpSession, Service, SessionKey, TransportIdentity};

struct GatedCloseTransport {
    close_started: Arc<Notify>,
    release_close: Arc<Notify>,
}

impl Transport<RoleClient> for GatedCloseTransport {
    type Error = io::Error;

    fn send(
        &mut self,
        _item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        std::future::ready(Ok(()))
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        std::future::pending().await
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.close_started.notify_one();
        self.release_close.notified().await;
        Ok(())
    }
}

fn gated_session() -> (McpSession, Arc<Notify>, Arc<Notify>) {
    let close_started = Arc::new(Notify::new());
    let release_close = Arc::new(Notify::new());
    let transport = GatedCloseTransport {
        close_started: close_started.clone(),
        release_close: release_close.clone(),
    };
    let cancellation = CancellationToken::new();
    let service: Service = rmcp::service::serve_directly_with_ct::<
        RoleClient,
        (),
        _,
        io::Error,
        rmcp::transport::TransportAdapterIdentity,
    >((), transport, None, cancellation.clone());
    let key = SessionKey::new(
        ProjectId::new(),
        std::env::temp_dir(),
        TransportIdentity::streamable_http("https://mcp.example.test"),
        ContentHash::sha256(b"test credential reference"),
        ContentHash::sha256(b"test credential revision"),
        ContentHash::sha256(b"test authorization context"),
    )
    .expect("temporary directory should canonicalize");
    let session = McpSession {
        key,
        service: tokio::sync::Mutex::new(service),
        catalog: tokio::sync::RwLock::new(Catalog::default()),
        cancellation,
        negotiated_protocol_version: "test".to_owned(),
    };
    (session, close_started, release_close)
}

#[tokio::test]
async fn session_reports_open_until_pending_rmcp_cleanup_finishes() {
    let (session, close_started, release_close) = gated_session();
    assert!(session.is_transport_open().await);

    let (result, service_closed, transport_closed) = {
        let mut service = session.service.lock().await;
        let peer = service.peer().clone();
        let result = service
            .close_with_timeout(Duration::from_millis(20))
            .await
            .expect("RMCP close task should not fail");
        (result, service.is_closed(), peer.is_transport_closed())
    };
    assert!(result.is_none(), "the gated cleanup should time out");
    assert!(service_closed, "RMCP relinquishes its handle on timeout");
    assert!(
        !transport_closed,
        "the service-side receiver remains open until cleanup completes"
    );
    assert!(session.cancellation.is_cancelled());
    assert!(
        session.is_transport_open().await,
        "shutdown intent does not mean RMCP transport cleanup has completed"
    );

    tokio::time::timeout(Duration::from_secs(1), close_started.notified())
        .await
        .expect("RMCP should enter transport.close before its timeout");
    release_close.notify_one();
    tokio::time::timeout(Duration::from_secs(1), async {
        while session.is_transport_open().await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("session should report closed after RMCP cleanup completes");
}

#[tokio::test]
async fn session_reports_closed_after_close_cleanup_completes() {
    let (session, close_started, release_close) = gated_session();
    let peer = session.service.lock().await.peer().clone();
    let session = Arc::new(session);
    let closing_session = Arc::clone(&session);
    let close = tokio::spawn(async move {
        let mut service = closing_session.service.lock().await;
        service.close_with_timeout(Duration::from_secs(1)).await
    });

    tokio::time::timeout(Duration::from_secs(1), close_started.notified())
        .await
        .expect("RMCP should enter transport.close");
    assert!(!peer.is_transport_closed());
    release_close.notify_one();

    let result = close
        .await
        .expect("RMCP close task should not panic")
        .expect("RMCP close should not fail");
    assert!(result.is_some(), "cleanup should complete before timeout");
    assert!(peer.is_transport_closed());
    assert!(!session.is_transport_open().await);
}
