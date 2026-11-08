use crate::{Runtime, RuntimeError};
use hull_core::{
    AttemptId, CommandId, Message, ProjectId, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::RouteId;

/// Frozen Generate pins used by a user-initiated seat message.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatMessageExecution {
    pub run: RunId,
    pub attempt: AttemptId,
    pub task: TaskId,
    pub scope: Scope,
    pub route: RouteId,
    pub route_source: SourceRevision,
    pub max_output_tokens: Option<u32>,
}

/// User request to submit a message to a seat. Actor and source command are assigned by Runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliverSeatMessageInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub message: Message,
    pub execution: SeatMessageExecution,
}

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Submitted { run: RunId },
}

impl Runtime {
    /// Submits a user message through the ordinary Generate admission path.
    ///
    /// Runtime owns the sender identity. Callers cannot submit a seat/system actor label through
    /// this host API. Sends are rejected while the seat has an active run so the draft remains
    /// available for retry instead of being held in process memory.
    ///
    /// # Errors
    /// Returns an error for invalid message content, an unavailable execution route, or a
    /// Store/Generate admission failure.
    pub async fn deliver_seat_message(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, false).await
    }

    /// Submits a user message using the seat's saved model selection.
    ///
    /// Unlike [`Runtime::deliver_seat_message`], the route pins supplied in `execution` are
    /// replaced by the current or pending seat selection during Runtime admission.
    ///
    /// # Errors
    /// Returns the same errors as [`Runtime::deliver_seat_message`], including when the selected
    /// seat route is unavailable.
    pub async fn deliver_seat_message_with_seat_model_selection(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, true).await
    }

    pub(super) async fn deliver_seat_message_inner(
        &self,
        mut input: DeliverSeatMessageInput,
        use_seat_model_selection: bool,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if use_seat_model_selection {
            input.execution.max_output_tokens = None;
        }
        if input.execution.scope.project() != input.project
            || input.message.role() != hull_core::Role::User
            || input.message.content().is_empty()
            || input.message.content().iter().any(|block| {
                !matches!(block, hull_core::ContentBlock::Text { text } if !text.trim().is_empty())
            })
        {
            return Err(RuntimeError::InvalidSeatMessage);
        }

        let run = input.execution.run;
        let key = (input.project, input.seat);
        let seat_is_active = {
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| hull_store::StoreError::Poisoned)?;
            active
                .values()
                .any(|active| active.project == key.0 && active.owner == key.1)
        };
        if seat_is_active {
            return Err(RuntimeError::SeatAlreadyRunning);
        }
        self.generate_for_seat_message(input, use_seat_model_selection)
            .await?;
        Ok(SeatMessageDelivery::Submitted { run })
    }
}
