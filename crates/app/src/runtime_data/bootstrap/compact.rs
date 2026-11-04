//! Explicit conversation compaction through the Runtime facade.

use super::RuntimeProjectData;
use hull_core::{CommandId, OwnerFence, SeatView as RuntimeSeatView, Timestamp, ViewAvailability};
use hull_runtime::{CompactContextInput, commands::CompactCommand};
use tokio_util::sync::CancellationToken;

impl RuntimeProjectData {
    pub(super) async fn compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        compact: CompactCommand,
    ) -> Result<(), String> {
        if seat.project != self.project {
            return Err("Select a seat in this project before compacting.".to_owned());
        }
        let owner = match &seat.generation {
            ViewAvailability::Available(Some(generation)) => {
                Some(OwnerFence::new(seat.seat, *generation))
            }
            ViewAvailability::Available(None) => None,
            _ => {
                return Err("Seat generation is unavailable. Refresh and try again.".to_owned());
            }
        };
        let route = self.resolve_start_route()?;
        let command = CommandId::new();
        let project = self.project;
        let seat_id = seat.seat;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Hull is shutting down. Reopen the project to compact context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                let (owner, acquired_holder) = if let Some(owner) = owner {
                    (owner, None)
                } else {
                    runtime
                        .reconcile_startup(project, 10_000)
                        .await
                        .map_err(|error| {
                            format!("The seat could not be prepared for compaction: {error}")
                        })?;
                    let holder = format!("app-compact-{command}");
                    let now = Timestamp::now();
                    let expires_at = Timestamp::from_utc(
                        now.as_utc() + std::time::Duration::from_secs(300),
                    );
                    let lease = runtime
                        .acquire_owner(project, seat_id, holder.clone(), expires_at)
                        .await
                        .map_err(|error| {
                            format!("The seat could not be prepared for compaction: {error}")
                        })?;
                    (lease.fence, Some(holder))
                };
                let input = CompactContextInput {
                    command_id: command,
                    project,
                    seat: seat_id,
                    owner,
                    route: route.route,
                    what_to_keep: compact.what_to_keep,
                    effort: route.defaults.effort,
                    max_output_tokens: route.defaults.max_output_tokens,
                    cancellation: CancellationToken::new(),
                };
                let result = runtime.compact_context(input).await;
                if let Some(holder) = acquired_holder
                    && let Err(error) = runtime.release_owner(project, owner, holder).await
                {
                    tracing::debug!(%error, %project, %seat_id, "could not release app compaction owner lease");
                }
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
