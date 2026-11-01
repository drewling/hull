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

#[cfg(test)]
mod tests {
    use super::super::staged_write_install_pause;
    use super::*;
    use crate::{ImportProjectDefinition, ImportProjectDefinitionSeat};
    use hull_core::{
        CommandId, ContentHash, FileWriteStatus, ProjectRelativePath, QueueItemId, RunContext,
        Scope, SourceRevision, TaskId, Timestamp,
    };
    use rusqlite::{Connection, TransactionBehavior, params};
    use std::{fs, sync::mpsc, time::Duration};

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "One concurrency regression exercises filesystem replacement, source CAS locking, and writer ordering."
    )]
    fn competing_source_update_waits_for_install_and_cas_settlement() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let database = directory.path().join("store.sqlite3");
        let root = directory.path().join("project");
        fs::create_dir_all(root.join("roles")).expect("create source directory");
        fs::write(root.join("roles/lead.md"), b"old instructions")
            .expect("write initial instructions");

        let store = Store::open(&database).expect("open Store");
        let project = ProjectId::new();
        let lead = SeatId::new();
        let expected_source = SourceRevision::new(
            ProjectRelativePath::new("roles/lead.md").expect("valid source path"),
            ContentHash::sha256(b"old instructions"),
        );
        store
            .import_project_definition(ImportProjectDefinition {
                command_id: CommandId::new(),
                project,
                name: "Concurrent source update".to_owned(),
                root: root.clone(),
                source_hash: ContentHash::sha256(b"definition"),
                manifest_hash: ContentHash::sha256(b"manifest"),
                project_lead_seat_id: lead,
                seats: vec![ImportProjectDefinitionSeat {
                    id: lead,
                    name: "Lead".to_owned(),
                    role: "lead".to_owned(),
                    instructions: expected_source.clone(),
                }],
                pods: Vec::new(),
                missions: Vec::new(),
            })
            .expect("import project definition");
        let expected = store
            .portable_project_definition_sources(project)
            .expect("read source references")
            .expect("portable source metadata")
            .references
            .into_iter()
            .find(|reference| reference.entity == PortableDefinitionEntity::Seat(lead))
            .expect("lead source reference");
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Update lead instructions",
                QueueItemId::new(),
                lead,
            )
            .expect("create source task");
        let operation = store
            .begin_project_operation(project)
            .expect("begin project operation");
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                lead,
                "source-cas-race-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
            )
            .expect("acquire lead owner")
            .fence;
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).expect("project scope"),
                    fence,
                    vec![expected.source.clone()],
                ),
                &operation_ref,
            )
            .expect("begin source run");

        let command_id = CommandId::new();
        store
            .prepare_lead_seat_instruction_write(
                PrepareLeadSeatInstructionWrite {
                    command_id,
                    project,
                    run,
                    project_root: root.clone(),
                    expected_source: expected,
                    bytes: b"installed instructions".to_vec(),
                    fence,
                    tool_round: None,
                },
                &operation_ref,
            )
            .expect("prepare source write");

        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let _pause =
            staged_write_install_pause::arm_settlement(project, run, entered_tx, resume_rx);
        let worker_store = store.clone();
        let worker_root = root.clone();
        let worker_operation = operation_ref.clone();
        let (installed_tx, installed_rx) = mpsc::channel();
        let installer = std::thread::spawn(move || {
            let result = worker_store
                .install_staged_write(&worker_root, command_id, fence, &worker_operation)
                .map(|record| record.status)
                .map_err(|error| error.to_string());
            let _ = installed_tx.send(result);
        });
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("installer pauses after filesystem replacement and before CAS settlement");

        let competing_hash = ContentHash::sha256(b"other instructions");
        let writer_database = database.clone();
        let writer_target = root.join("roles/lead.md");
        let writer_project = project.to_string();
        let writer_lead = lead.to_string();
        let writer_hash = competing_hash.to_string();
        let (attempting_tx, attempting_rx) = mpsc::channel();
        let (committed_tx, committed_rx) = mpsc::channel();
        let (updated_tx, updated_rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            let mut connection = Connection::open(writer_database).expect("open competing writer");
            connection
                .busy_timeout(Duration::from_secs(5))
                .expect("configure writer timeout");
            let _ = attempting_tx.send(());
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .expect("begin competing source update");
            transaction
                .execute(
                    "UPDATE portable_definition_sources SET content_hash=?3
                      WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
                    params![writer_project, writer_lead, writer_hash],
                )
                .expect("update competing source revision");
            transaction
                .commit()
                .expect("commit competing source update");
            let _ = committed_tx.send(());
            fs::write(writer_target, b"other instructions").expect("write competing revision");
            let _ = updated_tx.send(());
        });
        attempting_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("competing source writer starts");
        let committed_during_install = committed_rx
            .recv_timeout(Duration::from_millis(200))
            .is_ok();

        resume_tx.send(()).expect("resume install and settlement");
        let status = installed_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("installer returns")
            .expect("install succeeds");
        updated_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("competing update commits after install settlement");
        installer.join().expect("installer thread exits");
        writer.join().expect("source writer thread exits");

        assert!(!committed_during_install);
        assert_eq!(status, FileWriteStatus::Installed);
        assert_eq!(
            fs::read(root.join("roles/lead.md")).expect("read final instructions"),
            b"other instructions"
        );
        let current = store
            .portable_project_definition_sources(project)
            .expect("read final source reference")
            .expect("portable source metadata")
            .references
            .into_iter()
            .find(|reference| reference.entity == PortableDefinitionEntity::Seat(lead))
            .expect("lead source reference");
        assert_eq!(current.source.content_hash, competing_hash);
    }
}
