//! Explicit conversation compaction through the Runtime facade.

use super::RuntimeProjectData;
use hull_core::{CommandId, SeatView as RuntimeSeatView};
use hull_runtime::{CompactContextInput, RuntimeError, commands::CompactCommand};
use tokio_util::sync::CancellationToken;

impl RuntimeProjectData {
    pub(super) async fn clear_seat_transcript_context(
        &self,
        seat: RuntimeSeatView,
    ) -> Result<(), String> {
        if seat.project != self.project {
            return Err("Select a seat in this project before clearing context.".to_owned());
        }
        let command = CommandId::new();
        let project = self.project;
        let seat_id = seat.seat;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to clear context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .clear_transcript_context(project, seat_id, command)
                    .await
                    .map_err(|error| match error {
                        RuntimeError::ContextClearWhileRunActive => error.to_string(),
                        error => format!("Context could not be cleared for {command}: {error}"),
                    })
            })
            .await
            .map_err(|_| format!("Hull stopped before returning the clear result for {command}."))?
    }

    pub(super) async fn compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        compact: CompactCommand,
    ) -> Result<(), String> {
        if seat.project != self.project {
            return Err("Select a seat in this project before compacting.".to_owned());
        }
        let route = self.resolve_start_route()?;
        let command = CommandId::new();
        let project = self.project;
        let seat_id = seat.seat;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to compact context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        self
            .executor
            .spawn(async move {
                let _guard = guard;
                let input = CompactContextInput {
                    command_id: command,
                    project,
                    seat: seat_id,
                    route: route.route,
                    what_to_keep: compact.what_to_keep,
                    effort: route.defaults.effort,
                    max_output_tokens: route.defaults.max_output_tokens,
                    cancellation: CancellationToken::new(),
                };
                let result = runtime.compact_context(input).await;
                result.map(|_| ()).map_err(|error| {
                    format!(
                        "Compaction did not return a checkpoint receipt for {command}: {error}. The provider may have received the request; check the conversation before retrying."
                    )
                })
            })
            .await
            .map_err(|_| {
                format!("Hull stopped before returning the compaction result for {command}. Check the conversation before retrying.")
            })?
            .map_err(|error| {
                format!("Compaction failed for {command}: {error}. The summary may already be saved. Check the conversation before retrying.")
            })?;
        Ok(())
    }
}
