mod cli_help;
mod cli_init;
mod cli_missing_profile;
mod cli_truncation;
mod compact_cli;

use std::{
    fs,
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures_util::stream;
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, DeliveryPolicy, EventCursor, Message,
    MessageId, ProjectId, ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope,
    SeatId, SourceRevision, TaskId, TranscriptCursor, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration,
    cli::{self, CliCommand, parse_args},
};
use hull_store::Store;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct ReplyProvider(Arc<AtomicUsize>);

impl Provider for ReplyProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("CLI e2e response".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn route() -> Route {
    Route::new(
        RouteId::from("cli-test-route"),
        ProviderId::from("cli-test-provider"),
        "https://example.invalid",
        "cli-test-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

fn new_runtime(root: &Path, calls: &Arc<AtomicUsize>) -> Runtime {
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI test provider".into(),
            adapter: Arc::new(ReplyProvider(calls.clone())),
        }],
    )
    .unwrap()
}

#[path = "cli_acceptance/auth.rs"]
mod auth;
#[path = "cli_acceptance/history.rs"]
mod history;
#[path = "cli_acceptance/restart.rs"]
mod restart;
#[path = "cli_acceptance/tool_send.rs"]
mod tool_send;
#[path = "cli_acceptance/transcript.rs"]
mod transcript;
