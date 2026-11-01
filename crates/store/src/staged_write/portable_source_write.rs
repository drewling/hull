use super::super::{
    ContentHash, FileWriteReceipt, OwnerFence, PortableDefinitionEntity, PortableSourceReference,
    ProjectId, ProjectOperationRef, ProjectRelativePath, RunId, SeatId, Store, StoreError,
};
use rusqlite::{OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Store command for replacing a lead-authored seat instruction at its existing project path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PrepareLeadSeatInstructionWrite {
    pub command_id: super::super::CommandId,
    pub project: ProjectId,
    pub run: RunId,
    pub project_root: PathBuf,
    pub expected_source: PortableSourceReference,
    pub bytes: Vec<u8>,
    pub fence: OwnerFence,
    pub tool_round: Option<u64>,
}

impl Store {
    /// Persists and stages a fixed-path update to the active lead seat's portable instructions.
    /// The source reference is checked in the preparation transaction and again when installed.
    ///
    /// # Errors
    ///
    /// Returns a staged-write or operation error if the project, lead owner, expected source
    /// revision, run binding, or idempotent command receipt is invalid.
    pub fn prepare_lead_seat_instruction_write(
        &self,
        input: PrepareLeadSeatInstructionWrite,
        operation: &ProjectOperationRef,
    ) -> Result<FileWriteReceipt, StoreError> {
        let PortableDefinitionEntity::Seat(seat) = input.expected_source.entity else {
            return Err(StoreError::InvalidProjectDefinition);
        };
        let source = input.expected_source.source;
        self.prepare_staged_write_inner(
            input.command_id,
            &input.project_root,
            input.project,
            input.run,
            source.path,
            Some(source.content_hash),
            &input.bytes,
            input.fence,
            operation,
            input.tool_round,
            Some(seat),
        )
    }
}

pub(super) fn validate_expected_source(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    path: &ProjectRelativePath,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    let current: Option<(String, String)> = transaction
        .query_row(
            "SELECT path,content_hash FROM portable_definition_sources
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            rusqlite::params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((current_path, current_hash))
            if current_path == path.as_str() && current_hash == expected_hash.as_str() =>
        {
            Ok(())
        }
        _ => Err(StoreError::SourceRevisionChanged),
    }
}

pub(super) fn settle_source_revision(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    path: &ProjectRelativePath,
    expected_hash: &ContentHash,
    new_hash: &ContentHash,
) -> Result<bool, StoreError> {
    let current: Option<(String, String)> = transaction
        .query_row(
            "SELECT path,content_hash FROM portable_definition_sources
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            rusqlite::params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((current_path, current_hash)) = current else {
        return Ok(false);
    };
    if current_path != path.as_str() {
        return Ok(false);
    }
    if current_hash != expected_hash.as_str() {
        return Ok(false);
    }
    let updated = transaction.execute(
        "UPDATE portable_definition_sources SET content_hash=?4
          WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2
            AND path=?3 AND content_hash=?5",
        rusqlite::params![
            project.to_string(),
            seat.to_string(),
            path.as_str(),
            new_hash.as_str(),
            expected_hash.as_str(),
        ],
    )?;
    Ok(updated == 1)
}
