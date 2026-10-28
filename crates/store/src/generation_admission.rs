use hull_core::{
    Actor, ArtifactRef, AttemptId, CommandId, ContentHash, OwnerFence, RunContext, RunId, Scope,
    SeatId, SourceRevision, TaskId, Timestamp, WakeId,
};
use serde::{Deserialize, Serialize};

use super::{CommitReceipt, ProjectOperationRef, SeatMessageAdmissionInput, Store, StoreError};

/// SHA-256 digest of the canonical version 1 Generate payload.
///
/// The Runtime computes the digest over the complete external payload. Store adds the operation
/// domain separator when persisting the command receipt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratePayloadHashV1(pub ContentHash);

/// Durable result of a Generate admission. Exact command replays return the original run context
/// and receipt with `newly_admitted` false, without changing owner generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerateAdmission {
    pub receipt: CommitReceipt,
    pub context: RunContext,
    pub attempt: AttemptId,
    pub newly_admitted: bool,
}

/// Receipt-backed result of atomically admitting a new seat message or retaining it as held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatMessageAdmission {
    Held {
        record: hull_core::HeldDeliveryRecord,
        receipt: CommitReceipt,
    },
    Admitted(GenerateAdmission),
}

/// Existing wake claim and pinned input required to admit its linked work without a new lease.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub wake_revision: u64,
    pub input_revision: u64,
    pub input: ArtifactRef,
    pub fence: OwnerFence,
    pub holder: String,
}

fn expect_generate_admission(
    admission: SeatMessageAdmission,
) -> Result<GenerateAdmission, StoreError> {
    match admission {
        SeatMessageAdmission::Admitted(admission) => Ok(admission),
        SeatMessageAdmission::Held { .. } => Err(StoreError::InvalidTransition),
    }
}

impl Store {
    /// Atomically admits a provider Generate command, pinning its source and acquiring owner
    /// generation only for the first matching command ID and versioned payload hash.
    ///
    /// `payload_hash` must be the SHA-256 digest of the canonical full external Generate payload
    /// (run, attempt, task, scope, owner, route, route source, messages, and output limit). Exact
    /// retries return the original receipt and persisted context without acquiring a lease.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] when the command ID is reused with different
    /// payload data, [`StoreError::StaleFence`] when the seat has a live lease, or a typed
    /// validation/database error when the run cannot be admitted.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            None,
            operation,
        )
        .and_then(expect_generate_admission)
    }

    /// Admits generation under an existing wake claim and consumes the wake atomically with the
    /// run admission. The claim fence is validated and reused, never replaced by a new generation.
    ///
    /// # Errors
    /// Returns an error if the wake, claim, fence, task input pin, project, or automatic admission
    /// state is stale or ineligible, or if the command conflicts or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_wake_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        expires_at: Timestamp,
        held: &WakeGenerateAdmission,
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            &held.holder,
            expires_at,
            None,
            Some(held),
            None,
            operation,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically admits a new Generate and changes one selected held item to Submitted.
    /// Runtime must verify the held artifact bytes and hash before calling this method. Store
    /// compares that verified hash with the immutable reference and performs the held-row CAS,
    /// guard validation, Generate admission, events, and receipt in one immediate transaction.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, held delivery or control
    /// preconditions are stale, or the database cannot atomically persist the admission.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_held_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        held: &super::seat_view::HeldGenerateAdmission,
        operation: &ProjectOperationRef,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            Some(held),
            None,
            None,
            operation,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically records a user message as held or admits its Generate command.
    ///
    /// # Errors
    /// Returns an error when the user sender or command identity is invalid, control state is
    /// stale, the message conflicts with an existing receipt, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_seat_message(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        message: &SeatMessageAdmissionInput,
        operation: &ProjectOperationRef,
    ) -> Result<SeatMessageAdmission, StoreError> {
        if message.source.actor != Actor::User || message.source.command != command_id {
            return Err(StoreError::InvalidTransition);
        }
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            Some(message),
            operation,
        )
    }
}
