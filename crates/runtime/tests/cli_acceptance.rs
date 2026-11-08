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

#[test]
fn unusable_data_directory_prints_one_plain_error_and_exits_nonzero() {
    let root = TempDir::new().unwrap();
    let data_dir = root.path().join("not-a-directory");
    fs::write(&data_dir, "file").unwrap();

    for args in [
        vec!["status"],
        vec!["-p", "/help"],
        vec!["seat", "seat-id", "send", "/help"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(args)
            .env("HULL_DATA_DIR", &data_dir)
            .env("HULL_DISABLE_OPENAI_SIWC_KEYCHAIN", "1")
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.as_slice(), b"");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "hull: Hull could not create its data folder, so set HULL_DATA_DIR to a writable folder.\n"
        );
    }
}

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
