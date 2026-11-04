//! Explicit conversation compaction through the Runtime facade.

use super::RuntimeProjectData;
use hull_core::{CommandId, OwnerFence, SeatView as RuntimeSeatView, ViewAvailability};
use hull_runtime::{CompactContextInput, commands::CompactCommand};
use tokio_util::sync::CancellationToken;

impl RuntimeProjectData {
    pub(super) async fn compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        compact: CompactCommand,
    ) -> Result<(), String> {
        let ViewAvailability::Available(Some(generation)) = seat.generation else {
            return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
        };
        let route = self.resolve_start_route()?;
        let input = CompactContextInput {
            command_id: CommandId::new(),
            project: self.project,
            seat: seat.seat,
            owner: OwnerFence::new(seat.seat, generation),
            route: route.route,
            what_to_keep: compact.what_to_keep,
            effort: route.defaults.effort,
            max_output_tokens: route.defaults.max_output_tokens,
            cancellation: CancellationToken::new(),
        };
        if seat.project != self.project {
            return Err("Select a seat in this project before compacting.".to_owned());
        }
        let command = input.command_id;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to compact context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.compact_context(input).await
            })
            .await
            .map_err(|_| {
                format!("The Runtime stopped before returning a checkpoint receipt for {command}.")
            })?
            .map_err(|error| {
                format!("Compaction did not return a checkpoint receipt for {command}: {error}. The provider may have received the request; check the conversation before retrying.")
            })?;
        Ok(())
    }
}
