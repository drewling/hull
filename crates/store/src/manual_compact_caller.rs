//! Durable identities for explicit caller retries of manual compaction.
//!
//! The index contains no prompt text. Runtime verifies the private request artifact before
//! dispatch and before exposing a recovered request to an authorized caller.

use crate::{ProjectOperationRef, Store, StoreError, validate_project_seat};
use hull_core::{ArtifactRef, CommandId, ContentHash, ProjectId, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

mod discovery;
pub use discovery::CompactCallerRequestPage;

const MAX_BINDING_BYTES: usize = 8 * 1024;

/// Immutable binding saved before a caller may dispatch manual compaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ManualCompactCallerRequest {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub request_fingerprint: ContentHash,
    pub artifact: ArtifactRef,
}

impl Store {
    /// Saves the exact recovery binding, or accepts an identical concurrent registration.
    ///
    /// This is not dispatch authority. Runtime must still validate the artifact, current owner,
    /// source and existing uncertain-effect fences before invoking compaction.
    ///
    /// # Errors
    /// Returns an operation/scope error, a payload conflict, or a persistence error.
    pub fn register_manual_compact_caller_request(
        &self,
        request: &ManualCompactCallerRequest,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        let _operation_use = operation.enter(self, request.project)?;
        let encoded = serde_json::to_string(request)?;
        if encoded.len() > MAX_BINDING_BYTES {
            return Err(StoreError::MalformedRecord);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, request.project, request.seat)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT binding_json FROM manual_compact_caller_requests WHERE command_id=?1",
                    [request.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                if existing.len() > MAX_BINDING_BYTES {
                    return Err(StoreError::MalformedRecord);
                }
                let existing: ManualCompactCallerRequest = serde_json::from_str(&existing)?;
                if existing != *request {
                    return Err(StoreError::CommandPayloadConflict);
                }
            } else {
                transaction.execute(
                    "INSERT INTO manual_compact_caller_requests(command_id,project_id,seat_id,binding_json)
                     VALUES(?1,?2,?3,?4)",
                    params![
                        request.command_id.to_string(),
                        request.project.to_string(),
                        request.seat.to_string(),
                        encoded,
                    ],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reads one explicitly selected recovery identity within an authorized project and seat.
    ///
    /// The permit validates the project operation scope, not user identity. Runtime must
    /// authorize the local caller before lookup. Do not select by prompt text or recency.
    ///
    /// # Errors
    /// Returns an operation/scope error or an error for malformed persisted bindings.
    pub fn manual_compact_caller_request(
        &self,
        project: ProjectId,
        seat: SeatId,
        command_id: CommandId,
        operation: &ProjectOperationRef,
    ) -> Result<Option<ManualCompactCallerRequest>, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let encoded: Option<String> = transaction
                .query_row(
                    "SELECT binding_json FROM manual_compact_caller_requests
                     WHERE command_id=?1 AND project_id=?2 AND seat_id=?3",
                    params![
                        command_id.to_string(),
                        project.to_string(),
                        seat.to_string()
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if encoded
                .as_ref()
                .is_some_and(|encoded| encoded.len() > MAX_BINDING_BYTES)
            {
                return Err(StoreError::MalformedRecord);
            }
            let request = encoded
                .map(|encoded| serde_json::from_str::<ManualCompactCallerRequest>(&encoded))
                .transpose()?;
            if request.as_ref().is_some_and(|request| {
                request.command_id != command_id
                    || request.project != project
                    || request.seat != seat
            }) {
                return Err(StoreError::MalformedRecord);
            }
            transaction.commit()?;
            Ok(request)
        })
    }
}
