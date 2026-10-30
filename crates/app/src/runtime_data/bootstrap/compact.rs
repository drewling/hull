//! Explicit new compaction and saved-command retry through the Runtime facade.

use super::RuntimeProjectData;
use hull_core::{CommandId, OwnerFence, SeatView as RuntimeSeatView, ViewAvailability};
use hull_runtime::{CompactContextInput, DecisionReadContext, commands::CompactCommand};
use std::fmt::Write as _;
use tokio_util::sync::CancellationToken;

impl RuntimeProjectData {
    pub(super) async fn saved_compact_notice(
        &self,
        seat: RuntimeSeatView,
        after: Option<CommandId>,
    ) -> Result<String, String> {
        if seat.project != self.project {
            return Err("Select a seat in this project.".to_owned());
        }
        let context = DecisionReadContext::for_local_user(vec![self.project])
            .map_err(|error| error.to_string())?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Reopen the project to read saved compactions.".to_owned())?;
        let page = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .saved_compact_requests(&context, project, seat.seat, after)
                    .await
            })
            .await
            .map_err(|_| "The saved compaction read was interrupted.".to_owned())?
            .map_err(|error| error.to_string())?;
        if page.commands.is_empty() {
            return Ok("No saved compaction IDs on this page. Nothing was run.".to_owned());
        }
        let mut notice = String::from(
            "Saved compaction IDs. Nothing was run. A missing checkpoint receipt does not prove the provider was not called. Retrying an ID may make another provider call and incur another charge. Select an ID explicitly only if repeating that call is acceptable:\n",
        );
        for command in page.commands {
            let _ = writeln!(notice, "/compact-retry {command}");
        }
        if let Some(after) = page.next_after {
            let _ = write!(notice, "Next page: /compact-saved after {after}");
        }
        Ok(notice)
    }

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
        self.submit_compact_request(seat, input.command_id, Some(input))
            .await
    }

    pub(super) async fn retry_compact_seat_context(
        &self,
        seat: RuntimeSeatView,
        command: CommandId,
    ) -> Result<(), String> {
        self.submit_compact_request(seat, command, None).await
    }

    async fn submit_compact_request(
        &self,
        seat: RuntimeSeatView,
        command: CommandId,
        new_request: Option<CompactContextInput>,
    ) -> Result<(), String> {
        if seat.project != self.project {
            return Err("Select a seat in this project before compacting.".to_owned());
        }
        let context = DecisionReadContext::for_local_user(vec![self.project])
            .map_err(|error| error.to_string())?;
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "The Runtime is shutting down. Reopen the project to compact context.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor.spawn(async move {
            let _guard = guard;
            let input = match new_request {
                Some(input) => {
                    runtime.remember_compact_request(&context, &input).await?;
                    input
                }
                None => runtime.recover_compact_request(
                    &context, project, seat.seat, command, CancellationToken::new(),
                ).await?,
            };
            runtime.compact_context(input).await
        }).await
            .map_err(|_| format!("The Runtime stopped before returning a checkpoint receipt. This does not establish whether the provider received the request. Retrying /compact-retry {command} may make another provider call and incur another charge; a missing saved request will not run."))?
            .map_err(|error| format!("Compaction did not return a checkpoint receipt: {error}. No receipt does not prove the provider was not called. Retrying /compact-retry {command} may make another provider call and incur another charge; retry only if repeating that call is acceptable. Use /compact for a new request."))?;
        Ok(())
    }
}
