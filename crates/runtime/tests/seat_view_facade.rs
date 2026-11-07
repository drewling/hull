use futures_util::stream;
use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, CommandId, ContentBlock, ContentHash,
    ControlHolderId, DeliveryGuardState, DeliveryPolicy, EventCursor, Generation, Message,
    MessageId, ProjectId, ProjectRelativePath, QueueItemId, QuiescenceState, Role, RunContext,
    RunId, Scope, SeatControlOutcome, SeatId, SourceRevision, TaskId, Timestamp, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct GatedProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl Provider for GatedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            Ok(Box::pin(stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            })) as ProviderStream)
        })
    }
}

fn test_route() -> Route {
    Route::new(
        RouteId::from("held-submit-route"),
        ProviderId::from("held-submit-provider"),
        "https://example.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

fn make_runtime(directory: &TempDir, database: &std::path::Path) -> Runtime {
    Runtime::new(
        Store::open(database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap()
}

async fn create_project_and_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat view acceptance".into(),
            root: Some(std::env::temp_dir()),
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
}

#[path = "seat_view_facade/control.rs"]
mod control;
#[path = "seat_view_facade/takeover.rs"]
mod takeover;
#[path = "seat_view_facade/transcript.rs"]
mod transcript;
