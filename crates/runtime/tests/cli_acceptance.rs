use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures_util::stream;
use hull_core::{CommandId, DeliveryPolicy, ProjectId, SeatId, ViewAvailability};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode,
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
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_send_and_transcript_use_runtime_facade_and_survive_runtime_restart() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = new_runtime(directory.path(), &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "CLI acceptance".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();

    let projects = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Projects,
    )
    .await
    .unwrap();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(projects["projects"][0]["id"], project.to_string());
    assert_eq!(projects["next_offset"], serde_json::Value::Null);

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let request = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();
    let send_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap();
    assert_eq!(send_result["held"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let seat_view = projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat has a known generation");
    };
    let ViewAvailability::Available(revision) = seat_view.delivery.control_revision else {
        panic!("new seat has a known control revision");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            generation,
            revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();
    let send_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap();
    assert_eq!(send_result["held"], false);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = new_runtime(directory.path(), &calls);
    let transcript = cli::execute(
        &reopened,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains("CLI e2e response")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
