//! Explicit conversation compaction through the Runtime facade.

use super::RuntimeProjectData;
use hull_core::SeatView as RuntimeSeatView;
use hull_runtime::{
    CompactContextInput, ReadExecutionError, RuntimeError, commands::CompactCommand,
};
use tokio_util::sync::CancellationToken;

impl super::RuntimeHostData {
    /// Starts the seat's chat fresh: new provider context, older runs hidden, nothing deleted.
    /// `None` selects the Hull lead.
    pub(crate) async fn clear_chat(
        &self,
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
    ) -> Result<(), String> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .clear_transcript_context(project, seat)
                    .await
                    .map_err(|error| match error {
                        RuntimeError::ContextClearWhileRunActive => error.to_string(),
                        error => format!("Context could not be cleared: {error}"),
                    })
            })
            .await
            .map_err(|error| match error {
                ReadExecutionError::Closed => {
                    "Hull is shutting down. Reopen the project to clear context.".to_owned()
                }
                _ => "Hull stopped before returning the clear result.".to_owned(),
            })?
    }
}

impl RuntimeProjectData {
    pub(super) async fn compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        compact: CompactCommand,
    ) -> Result<(), String> {
        if seat.project != self.project {
            return Err("Select a seat in this project before compacting.".to_owned());
        }
        let route = super::RuntimeModelData::new(self.host_data(), Some(self.project))
            .resolve_seat_route(seat.seat)
            .await?;
        self.host_data()
            .compact_context(Some(self.project), seat.seat, compact, route)
            .await
    }
}

impl super::RuntimeHostData {
    pub(super) async fn compact_context(
        &self,
        project: Option<hull_core::ProjectId>,
        seat_id: hull_core::SeatId,
        compact: CompactCommand,
        route: super::provider_routes::ResolvedStartRoute,
    ) -> Result<(), String> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                let input = CompactContextInput {
                    project,
                    seat: seat_id,
                    route: route.route,
                    what_to_keep: compact.what_to_keep,
                    effort: route.defaults.effort,
                    max_output_tokens: route.defaults.max_output_tokens,
                    cancellation: CancellationToken::new(),
                };
                runtime.compact_context(input).await.map(|_| ())
            })
            .await
            .map_err(|error| match error {
                ReadExecutionError::Closed => {
                    "Hull is shutting down. Reopen the project to compact context.".to_owned()
                }
                _ => "Hull stopped before returning the compaction result.".to_owned(),
            })?
            .map_err(|error| match error {
                RuntimeError::NothingToCompact => error.to_string(),
                RuntimeError::Provider(error) => error.to_string(),
                _ => format!("Compaction failed: {error}"),
            })?;
        Ok(())
    }
}
