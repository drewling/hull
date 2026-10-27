use super::{
    AttemptId, ContentHash, Generation, OwnerFence, ProjectId, RunId, SeatId, Store, StoreError,
    Timestamp, TranscriptRecord, parse_id, validate_fence,
};
use hull_core::MessageId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

/// Immutable metadata for a content-addressed prompt summary admitted for one seat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextCheckpointAdmission {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub checkpoint_hash: ContentHash,
    pub parent_hash: Option<ContentHash>,
    pub authority_run: RunId,
    pub authority_attempt: AttemptId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub owner_generation: Generation,
    pub format_version: u32,
    pub summary_version: u32,
}

/// Store-side compare-and-admit request for an immutable context checkpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmitContextCheckpointInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub authority_run: RunId,
    pub authority_attempt: AttemptId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub owner: OwnerFence,
    pub expected_revision: u64,
    pub expected_parent: Option<ContentHash>,
    pub checkpoint_hash: ContentHash,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub format_version: u32,
    pub summary_version: u32,
    pub now: Timestamp,
}

/// Stable fingerprint of one run's committed transcript snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextTranscriptSnapshot {
    pub high_water: Option<u64>,
    pub fingerprint: ContentHash,
}

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 27 {
        return Err(StoreError::MalformedRecord);
    }
    if version == 25 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE context_compaction_checkpoints(
             project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
             seat_id TEXT NOT NULL,
             revision INTEGER NOT NULL CHECK(revision > 0),
             checkpoint_hash TEXT NOT NULL,
             parent_hash TEXT,
             source_run TEXT NOT NULL,
             source_attempt TEXT NOT NULL,
             source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
             source_transcript_fingerprint TEXT NOT NULL,
             covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
             covered_through TEXT,
             source_prefix_hash TEXT NOT NULL,
             owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
             format_version INTEGER NOT NULL CHECK(format_version > 0),
             summary_version INTEGER NOT NULL CHECK(summary_version > 0),
             PRIMARY KEY(project_id,seat_id,revision),
             UNIQUE(project_id,seat_id,checkpoint_hash),
             FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
             FOREIGN KEY(project_id,seat_id,parent_hash)
                 REFERENCES context_compaction_checkpoints(project_id,seat_id,checkpoint_hash)
         );
             PRAGMA user_version=26;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 26 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE context_compaction_checkpoints_with_authority(
                 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 seat_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 checkpoint_hash TEXT NOT NULL,
                 parent_hash TEXT,
                 authority_run TEXT NOT NULL,
                 authority_attempt TEXT NOT NULL,
                 source_run TEXT NOT NULL,
                 source_attempt TEXT NOT NULL,
                 source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
                 source_transcript_fingerprint TEXT NOT NULL,
                 covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
                 covered_through TEXT,
                 source_prefix_hash TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 format_version INTEGER NOT NULL CHECK(format_version > 0),
                 summary_version INTEGER NOT NULL CHECK(summary_version > 0),
                 PRIMARY KEY(project_id,seat_id,revision),
                 UNIQUE(project_id,seat_id,checkpoint_hash),
                 FOREIGN KEY(authority_run,authority_attempt) REFERENCES attempts(run_id,attempt_id),
                 FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
                 FOREIGN KEY(project_id,seat_id,parent_hash)
                     REFERENCES context_compaction_checkpoints_with_authority(project_id,seat_id,checkpoint_hash)
             );
             INSERT INTO context_compaction_checkpoints_with_authority(
                 project_id,seat_id,revision,checkpoint_hash,parent_hash,
                 authority_run,authority_attempt,source_run,source_attempt,
                 source_high_water,source_transcript_fingerprint,covered_message_count,
                 covered_through,source_prefix_hash,owner_generation,format_version,summary_version
             )
             SELECT project_id,seat_id,revision,checkpoint_hash,parent_hash,
                    source_run,source_attempt,source_run,source_attempt,
                    source_high_water,source_transcript_fingerprint,covered_message_count,
                    covered_through,source_prefix_hash,owner_generation,format_version,summary_version
               FROM context_compaction_checkpoints
              ORDER BY project_id,seat_id,revision;
             DROP TABLE context_compaction_checkpoints;
             ALTER TABLE context_compaction_checkpoints_with_authority
                 RENAME TO context_compaction_checkpoints;
             PRAGMA user_version=27;",
        )?;
        transaction.commit()?;
    }
    let final_version: i64 =
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if final_version != 27 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(())
}

impl Store {
    /// Returns a fingerprint and high-water mark for the run's committed transcript references.
    ///
    /// # Errors
    /// Returns `RunNotFound` for an unknown run or a database/record decoding error.
    pub fn context_transcript_snapshot(
        &self,
        run: RunId,
    ) -> Result<ContextTranscriptSnapshot, StoreError> {
        self.with_connection(|connection| {
            load_transcript_source(connection, run).map(|(_, snapshot)| snapshot)
        })
    }

    /// Returns transcript rows and their fingerprint from the same Store read snapshot.
    ///
    /// # Errors
    /// Returns `RunNotFound` for an unknown run or a database/record decoding error.
    pub fn context_transcripts_with_snapshot(
        &self,
        run: RunId,
    ) -> Result<(Vec<TranscriptRecord>, ContextTranscriptSnapshot), StoreError> {
        self.with_connection(|connection| load_transcript_source(connection, run))
    }

    /// Lists only checkpoint metadata that crossed the Store admission fence.
    ///
    /// # Errors
    /// Returns an error when the project or seat is outside the requested scope or stored metadata
    /// cannot be decoded.
    pub fn context_checkpoint_admissions(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ContextCheckpointAdmission>, StoreError> {
        self.with_connection(|connection| {
            let belongs: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![seat.to_string(), project.to_string()],
                |row| row.get(0),
            )?;
            if !belongs {
                return Err(StoreError::SeatNotFound);
            }
            let mut statement = connection.prepare(
                "SELECT revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                        source_run,source_attempt,
                        source_high_water,source_transcript_fingerprint,
                        covered_message_count,covered_through,
                        source_prefix_hash,owner_generation,format_version,summary_version
                   FROM context_compaction_checkpoints
                  WHERE project_id=?1 AND seat_id=?2 ORDER BY revision ASC",
            )?;
            let rows =
                statement.query_map(params![project.to_string(), seat.to_string()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, Option<String>>(10)?,
                        row.get::<_, String>(11)?,
                        row.get::<_, i64>(12)?,
                        row.get::<_, i64>(13)?,
                        row.get::<_, i64>(14)?,
                    ))
                })?;
            rows.map(|row| {
                let (
                    revision,
                    checkpoint_hash,
                    parent_hash,
                    authority_run,
                    authority_attempt,
                    source_run,
                    source_attempt,
                    source_high_water,
                    source_transcript_fingerprint,
                    covered_message_count,
                    covered_through,
                    source_prefix_hash,
                    owner_generation,
                    format_version,
                    summary_version,
                ) = row?;
                Ok(ContextCheckpointAdmission {
                    project,
                    seat,
                    revision: positive_u64(revision)?,
                    checkpoint_hash: parse_content_hash(checkpoint_hash)?,
                    parent_hash: parent_hash.map(parse_content_hash).transpose()?,
                    authority_run: parse_id(&authority_run)?,
                    authority_attempt: parse_id(&authority_attempt)?,
                    source_run: parse_id(&source_run)?,
                    source_attempt: parse_id(&source_attempt)?,
                    source_high_water: source_high_water.map(nonnegative_u64).transpose()?,
                    source_transcript_fingerprint: parse_content_hash(
                        source_transcript_fingerprint,
                    )?,
                    covered_message_count: nonnegative_u64(covered_message_count)?,
                    covered_through: covered_through.map(|value| parse_id(&value)).transpose()?,
                    source_prefix_hash: parse_content_hash(source_prefix_hash)?,
                    owner_generation: Generation::new(positive_u64(owner_generation)?).map_err(
                        |source| StoreError::caused(StoreError::MalformedRecord, source),
                    )?,
                    format_version: positive_u32(format_version)?,
                    summary_version: positive_u32(summary_version)?,
                })
            })
            .collect()
        })
    }

    /// Atomically admits a durable immutable summary after validating its source and owner fences.
    ///
    /// The caller writes and verifies the content-addressed artifact before calling this method.
    /// The immediate transaction serializes admission with owner/control changes, cancellation,
    /// attempt finalization, and transcript writes.
    ///
    /// # Errors
    /// Returns a conflict for a stale revision, parent, source high-water, or fence, and an
    /// invalid-transition error when the run or attempt is no longer active.
    pub fn admit_context_checkpoint(
        &self,
        input: AdmitContextCheckpointInput,
    ) -> Result<ContextCheckpointAdmission, StoreError> {
        if input.owner.seat != input.seat
            || input.covered_message_count == 0
            || input.covered_message_count > i64::MAX as u64
            || input.covered_through.is_none()
            || input.format_version == 0
            || input.summary_version == 0
        {
            return Err(StoreError::InvalidTransition);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, input.owner)?;
            super::seat_view::ensure_automatic_admission(
                &transaction,
                input.project,
                input.seat,
                input.now,
            )?;
            let seat_belongs: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
                params![input.seat.to_string(), input.project.to_string()],
                |row| row.get(0),
            )?;
            if !seat_belongs {
                return Err(StoreError::SeatNotFound);
            }
            validate_checkpoint_authority_and_source(&transaction, &input)?;
            let current_revision = validate_checkpoint_parent(&transaction, &input)?;
            let revision = current_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            insert_checkpoint_row(&transaction, &input, revision)?;
            transaction.commit()?;
            Ok(ContextCheckpointAdmission {
                project: input.project,
                seat: input.seat,
                revision,
                checkpoint_hash: input.checkpoint_hash.clone(),
                parent_hash: input.expected_parent.clone(),
                authority_run: input.authority_run,
                authority_attempt: input.authority_attempt,
                source_run: input.source_run,
                source_attempt: input.source_attempt,
                source_high_water: input.source_high_water,
                source_transcript_fingerprint: input.source_transcript_fingerprint,
                covered_message_count: input.covered_message_count,
                covered_through: input.covered_through,
                source_prefix_hash: input.source_prefix_hash.clone(),
                owner_generation: input.owner.generation,
                format_version: input.format_version,
                summary_version: input.summary_version,
            })
        })
    }
}

fn validate_checkpoint_authority_and_source(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
) -> Result<(), StoreError> {
    let authority: Option<(String, String)> = transaction
        .query_row(
            "SELECT project_id,state FROM runs WHERE id=?1",
            [input.authority_run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((run_project, run_state)) = authority else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&run_project)? != input.project || run_state != "running" {
        return Err(StoreError::InvalidTransition);
    }

    let attempt: Option<(String, i64, String)> = transaction
        .query_row(
            "SELECT state,owner_generation,owner_seat FROM attempts
              WHERE run_id=?1 AND attempt_id=?2",
            params![
                input.authority_run.to_string(),
                input.authority_attempt.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((attempt_state, attempt_generation, attempt_seat)) = attempt else {
        return Err(StoreError::AttemptNotFound);
    };
    if attempt_state != "running"
        || positive_u64(attempt_generation)? != input.owner.generation.get()
        || parse_id::<SeatId>(&attempt_seat)? != input.seat
    {
        return Err(StoreError::InvalidTransition);
    }

    let source: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT r.project_id,r.state,a.owner_seat,a.state
               FROM runs r JOIN attempts a ON a.run_id=r.id
              WHERE r.id=?1 AND a.attempt_id=?2",
            params![
                input.source_run.to_string(),
                input.source_attempt.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source_project, source_run_state, source_seat, source_attempt_state)) = source else {
        return Err(StoreError::AttemptNotFound);
    };
    if parse_id::<ProjectId>(&source_project)? != input.project
        || parse_id::<SeatId>(&source_seat)? != input.seat
        || if input.source_run == input.authority_run
            && input.source_attempt == input.authority_attempt
        {
            source_run_state != "running" || source_attempt_state != "running"
        } else {
            source_run_state != "completed" || source_attempt_state != "completed"
        }
    {
        return Err(StoreError::InvalidTransition);
    }

    let (_, transcript_snapshot) = load_transcript_source(transaction, input.source_run)?;
    if transcript_snapshot.high_water != input.source_high_water
        || transcript_snapshot.fingerprint != input.source_transcript_fingerprint
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_checkpoint_parent(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
) -> Result<u64, StoreError> {
    let current_revision: Option<i64> = transaction.query_row(
        "SELECT MAX(revision) FROM context_compaction_checkpoints
          WHERE project_id=?1 AND seat_id=?2",
        params![input.project.to_string(), input.seat.to_string()],
        |row| row.get(0),
    )?;
    let current_revision = current_revision.map(positive_u64).transpose()?.unwrap_or(0);
    if current_revision != input.expected_revision
        || (current_revision == 0) != input.expected_parent.is_none()
    {
        return Err(StoreError::RevisionConflict);
    }
    if let Some(parent) = &input.expected_parent {
        let parent_row: Option<(i64, i64, i64)> = transaction
            .query_row(
                "SELECT revision,covered_message_count,owner_generation
                   FROM context_compaction_checkpoints
                  WHERE project_id=?1 AND seat_id=?2 AND checkpoint_hash=?3",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    parent.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let has_child: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_compaction_checkpoints
              WHERE project_id=?1 AND seat_id=?2 AND parent_hash=?3)",
            params![
                input.project.to_string(),
                input.seat.to_string(),
                parent.to_string()
            ],
            |row| row.get(0),
        )?;
        let Some((parent_revision, parent_coverage, parent_generation)) = parent_row else {
            return Err(StoreError::RevisionConflict);
        };
        let parent_coverage = nonnegative_u64(parent_coverage)?;
        let parent_generation = positive_u64(parent_generation)?;
        let child_coverage = input.covered_message_count;
        let child_generation = input.owner.generation.get();
        if positive_u64(parent_revision)? != current_revision
            || has_child
            || !checkpoint_frontier_advances(
                parent_coverage,
                parent_generation,
                child_coverage,
                child_generation,
            )
        {
            return Err(StoreError::RevisionConflict);
        }
    }
    Ok(current_revision)
}

fn checkpoint_frontier_advances(
    parent_coverage: u64,
    parent_generation: u64,
    child_coverage: u64,
    child_generation: u64,
) -> bool {
    child_coverage >= parent_coverage
        && child_generation >= parent_generation
        && (child_coverage > parent_coverage || child_generation > parent_generation)
}

fn insert_checkpoint_row(
    transaction: &Transaction<'_>,
    input: &AdmitContextCheckpointInput,
    revision: u64,
) -> Result<(), StoreError> {
    let db_revision = i64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let db_generation = i64::try_from(input.owner.generation.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let high_water = input
        .source_high_water
        .map(i64::try_from)
        .transpose()
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    transaction.execute(
        "INSERT INTO context_compaction_checkpoints(
             project_id,seat_id,revision,checkpoint_hash,parent_hash,
             authority_run,authority_attempt,source_run,source_attempt,
             source_high_water,source_transcript_fingerprint,
             covered_message_count,covered_through,
             source_prefix_hash,owner_generation,format_version,summary_version
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![
            input.project.to_string(),
            input.seat.to_string(),
            db_revision,
            input.checkpoint_hash.to_string(),
            input.expected_parent.as_ref().map(ToString::to_string),
            input.authority_run.to_string(),
            input.authority_attempt.to_string(),
            input.source_run.to_string(),
            input.source_attempt.to_string(),
            high_water,
            input.source_transcript_fingerprint.to_string(),
            i64::try_from(input.covered_message_count)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            input.covered_through.map(|id| id.to_string()),
            input.source_prefix_hash.to_string(),
            db_generation,
            i64::from(input.format_version),
            i64::from(input.summary_version),
        ],
    )?;
    Ok(())
}

fn parse_content_hash(value: String) -> Result<ContentHash, StoreError> {
    ContentHash::new(value)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn positive_u64(value: i64) -> Result<u64, StoreError> {
    let value = u64::try_from(value)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if value == 0 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(value)
}

fn load_transcript_source(
    connection: &Connection,
    run: RunId,
) -> Result<(Vec<TranscriptRecord>, ContextTranscriptSnapshot), StoreError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::RunNotFound);
    }
    let mut statement = connection.prepare(
        "SELECT sequence,artifact_json FROM transcripts WHERE run_id=?1 ORDER BY sequence",
    )?;
    let rows = statement
        .query_map([run.to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let high_water = rows
        .last()
        .map(|(sequence, _)| nonnegative_u64(*sequence))
        .transpose()?;
    let snapshot_bytes = serde_json::to_vec(&(run, &rows))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let records = rows
        .iter()
        .map(|(sequence, artifact_json)| {
            Ok(TranscriptRecord {
                run,
                sequence: nonnegative_u64(*sequence)?,
                artifact: serde_json::from_str(artifact_json)?,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok((
        records,
        ContextTranscriptSnapshot {
            high_water,
            fingerprint: ContentHash::sha256(&snapshot_bytes),
        },
    ))
}

fn nonnegative_u64(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn positive_u32(value: i64) -> Result<u32, StoreError> {
    u32::try_from(positive_u64(value)?)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

#[cfg(test)]
mod tests {
    use super::{AdmitContextCheckpointInput, Store, StoreError, checkpoint_frontier_advances};
    use hull_core::{
        ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash,
        OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState,
        Scope, SeatId, SourceRevision, TaskId, Timestamp,
    };
    use tempfile::TempDir;

    struct RunningRun {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
    }

    fn running_run() -> RunningRun {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Checkpoint admission")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Checkpoint seat", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Checkpoint admission",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let fence = store
            .acquire_owner(
                seat,
                "checkpoint-admission-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision.clone()],
                ),
            )
            .unwrap();
        let attempt = AttemptId::new();
        store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
            )
            .unwrap();
        RunningRun {
            _directory: directory,
            store,
            project,
            seat,
            run,
            attempt,
            fence,
        }
    }

    fn admission_input(
        running: &RunningRun,
        expected_revision: u64,
        snapshot: &super::ContextTranscriptSnapshot,
    ) -> AdmitContextCheckpointInput {
        AdmitContextCheckpointInput {
            project: running.project,
            seat: running.seat,
            authority_run: running.run,
            authority_attempt: running.attempt,
            source_run: running.run,
            source_attempt: running.attempt,
            owner: running.fence,
            expected_revision,
            expected_parent: None,
            checkpoint_hash: ContentHash::sha256(b"summary artifact"),
            source_high_water: snapshot.high_water,
            source_transcript_fingerprint: snapshot.fingerprint.clone(),
            covered_message_count: 1,
            covered_through: Some(hull_core::MessageId::new()),
            source_prefix_hash: ContentHash::sha256(b"source prefix"),
            format_version: 1,
            summary_version: 1,
            now: Timestamp::from_utc(chrono::Utc::now()),
        }
    }

    fn terminal_source_run(
        running: &RunningRun,
        project: ProjectId,
        seat: SeatId,
    ) -> (RunId, AttemptId) {
        source_run_with_state(
            running,
            project,
            seat,
            AttemptState::Completed,
            RunState::Completed,
        )
    }

    fn source_run_with_state(
        running: &RunningRun,
        project: ProjectId,
        seat: SeatId,
        attempt_state: AttemptState,
        run_state: RunState,
    ) -> (RunId, AttemptId) {
        let task = TaskId::new();
        running
            .store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Source history",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let source_fence = if project == running.project && seat == running.seat {
            running.fence
        } else {
            running
                .store
                .acquire_owner(
                    seat,
                    "checkpoint-source-test",
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                )
                .unwrap()
                .fence
        };
        let revision = SourceRevision::new(
            ProjectRelativePath::new("source.md").unwrap(),
            ContentHash::sha256(b"source"),
        );
        let run = RunId::new();
        running
            .store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    source_fence,
                    vec![revision.clone()],
                ),
            )
            .unwrap();
        let attempt = AttemptId::new();
        running
            .store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: revision,
                    credential_ref: None,
                },
                source_fence,
            )
            .unwrap();
        running
            .store
            .transition_attempt(CommandId::new(), run, attempt, attempt_state, source_fence)
            .unwrap();
        running
            .store
            .transition_run(CommandId::new(), run, run_state, source_fence)
            .unwrap();
        (run, attempt)
    }

    #[test]
    fn checkpoint_admission_rechecks_transcript_snapshot_and_revision() {
        let running = running_run();
        let stale_snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        running
            .store
            .commit_transcript(
                CommandId::new(),
                running.run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/one.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript one"),
                    media_type: Some("application/json".to_owned()),
                },
                1,
                running.fence,
            )
            .unwrap();

        let stale_result =
            running
                .store
                .admit_context_checkpoint(admission_input(&running, 0, &stale_snapshot));
        assert!(
            matches!(stale_result, Err(StoreError::RevisionConflict)),
            "unexpected stale-snapshot admission result: {stale_result:?}"
        );

        let current_snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted = running
            .store
            .admit_context_checkpoint(admission_input(&running, 0, &current_snapshot))
            .unwrap();
        assert_eq!(admitted.revision, 1);
        assert_eq!(
            running
                .store
                .context_checkpoint_admissions(running.project, running.seat)
                .unwrap(),
            vec![admitted.clone()]
        );

        assert!(matches!(
            running
                .store
                .admit_context_checkpoint(admission_input(&running, 0, &current_snapshot,)),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            running
                .store
                .admit_context_checkpoint(admission_input(&running, 1, &current_snapshot)),
            Err(StoreError::RevisionConflict)
        ));

        let mut next = admission_input(&running, 1, &current_snapshot);
        next.expected_parent = Some(admitted.checkpoint_hash.clone());
        next.checkpoint_hash = ContentHash::sha256(b"next checkpoint");
        next.covered_message_count = 2;
        let second = running
            .store
            .admit_context_checkpoint(next.clone())
            .unwrap();
        assert_eq!(second.revision, 2);
        assert!(matches!(
            running.store.admit_context_checkpoint(next),
            Err(StoreError::RevisionConflict)
        ));
    }

    #[test]
    fn checkpoint_frontier_rejects_either_incomparable_parent_metric() {
        assert!(!checkpoint_frontier_advances(10, 4, 9, 5));
        assert!(!checkpoint_frontier_advances(10, 5, 11, 4));
        assert!(!checkpoint_frontier_advances(10, 5, 10, 5));
        assert!(checkpoint_frontier_advances(10, 4, 10, 5));
        assert!(checkpoint_frontier_advances(10, 4, 11, 4));
    }

    #[test]
    fn checkpoint_admission_separates_authority_from_same_seat_source_history() {
        let running = running_run();
        let (source_run, source_attempt) =
            terminal_source_run(&running, running.project, running.seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        let admitted = running.store.admit_context_checkpoint(input).unwrap();

        assert_eq!(admitted.authority_run, running.run);
        assert_eq!(admitted.authority_attempt, running.attempt);
        assert_eq!(admitted.source_run, source_run);
        assert_eq!(admitted.source_attempt, source_attempt);
    }

    #[test]
    fn checkpoint_admission_rejects_non_completed_distinct_source_history() {
        let running = running_run();
        for (attempt_state, run_state) in [
            (AttemptState::Interrupted, RunState::Interrupted),
            (AttemptState::Cancelled, RunState::Cancelled),
            (AttemptState::Failed, RunState::Failed),
            (AttemptState::Failed, RunState::Uncertain),
        ] {
            let (source_run, source_attempt) = source_run_with_state(
                &running,
                running.project,
                running.seat,
                attempt_state,
                run_state,
            );
            let snapshot = running
                .store
                .context_transcript_snapshot(source_run)
                .unwrap();
            let mut input = admission_input(&running, 0, &snapshot);
            input.source_run = source_run;
            input.source_attempt = source_attempt;

            assert!(matches!(
                running.store.admit_context_checkpoint(input),
                Err(StoreError::InvalidTransition)
            ));
        }
    }

    #[test]
    fn checkpoint_admission_rejects_source_history_owned_by_another_seat() {
        let running = running_run();
        let other_seat = SeatId::new();
        running
            .store
            .create_seat(
                CommandId::new(),
                running.project,
                other_seat,
                "Other seat",
                "worker",
            )
            .unwrap();
        let (source_run, source_attempt) =
            terminal_source_run(&running, running.project, other_seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        assert!(matches!(
            running.store.admit_context_checkpoint(input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_source_history_from_another_project() {
        let running = running_run();
        let other_project = ProjectId::new();
        let other_seat = SeatId::new();
        running
            .store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        running
            .store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other project seat",
                "worker",
            )
            .unwrap();
        let (source_run, source_attempt) = terminal_source_run(&running, other_project, other_seat);
        let snapshot = running
            .store
            .context_transcript_snapshot(source_run)
            .unwrap();
        let mut input = admission_input(&running, 0, &snapshot);
        input.source_run = source_run;
        input.source_attempt = source_attempt;

        assert!(matches!(
            running.store.admit_context_checkpoint(input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_cancelled_authority_attempt() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        running
            .store
            .cancel_run_attempt(
                CommandId::new(),
                running.run,
                running.attempt,
                running.fence,
            )
            .unwrap();

        assert!(matches!(
            running.store.admit_context_checkpoint(input),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn checkpoint_admission_rejects_superseded_authority_fence() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let input = admission_input(&running, 0, &snapshot);
        {
            let connection = running.store.inner.connection.lock().unwrap();
            connection
                .execute(
                    "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
                    rusqlite::params![chrono::Utc::now().to_rfc3339(), running.seat.to_string()],
                )
                .unwrap();
        }
        running
            .store
            .acquire_owner(
                running.seat,
                "replacement-owner",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap();

        assert!(matches!(
            running.store.admit_context_checkpoint(input),
            Err(StoreError::StaleFence)
        ));
    }

    #[test]
    fn schema_26_checkpoint_migration_preserves_rows_and_backfills_authority() {
        let running = running_run();
        let snapshot = running
            .store
            .context_transcript_snapshot(running.run)
            .unwrap();
        let admitted = running
            .store
            .admit_context_checkpoint(admission_input(&running, 0, &snapshot))
            .unwrap();

        let mut connection = running.store.inner.connection.lock().unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 BEGIN IMMEDIATE;
                 CREATE TABLE context_compaction_checkpoints_legacy(
                     project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                     seat_id TEXT NOT NULL,
                     revision INTEGER NOT NULL CHECK(revision > 0),
                     checkpoint_hash TEXT NOT NULL,
                     parent_hash TEXT,
                     source_run TEXT NOT NULL,
                     source_attempt TEXT NOT NULL,
                     source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
                     source_transcript_fingerprint TEXT NOT NULL,
                     covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
                     covered_through TEXT,
                     source_prefix_hash TEXT NOT NULL,
                     owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                     format_version INTEGER NOT NULL CHECK(format_version > 0),
                     summary_version INTEGER NOT NULL CHECK(summary_version > 0),
                     PRIMARY KEY(project_id,seat_id,revision),
                     UNIQUE(project_id,seat_id,checkpoint_hash),
                     FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
                     FOREIGN KEY(project_id,seat_id,parent_hash)
                         REFERENCES context_compaction_checkpoints_legacy(project_id,seat_id,checkpoint_hash)
                 );
                 INSERT INTO context_compaction_checkpoints_legacy(
                     project_id,seat_id,revision,checkpoint_hash,parent_hash,source_run,
                     source_attempt,source_high_water,source_transcript_fingerprint,
                     covered_message_count,covered_through,source_prefix_hash,
                     owner_generation,format_version,summary_version
                 )
                 SELECT project_id,seat_id,revision,checkpoint_hash,parent_hash,source_run,
                        source_attempt,source_high_water,source_transcript_fingerprint,
                        covered_message_count,covered_through,source_prefix_hash,
                        owner_generation,format_version,summary_version
                   FROM context_compaction_checkpoints;
                 DROP TABLE context_compaction_checkpoints;
                 ALTER TABLE context_compaction_checkpoints_legacy
                     RENAME TO context_compaction_checkpoints;
                 PRAGMA user_version=26;
                 COMMIT;
                 PRAGMA foreign_keys=ON;",
            )
            .unwrap();
        super::migrate(&mut connection).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 27);
        let violations: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!violations);
        drop(connection);

        let migrated = running
            .store
            .context_checkpoint_admissions(running.project, running.seat)
            .unwrap();
        assert_eq!(migrated.len(), 1);
        assert_eq!(migrated[0].checkpoint_hash, admitted.checkpoint_hash);
        assert_eq!(migrated[0].authority_run, admitted.source_run);
        assert_eq!(migrated[0].authority_attempt, admitted.source_attempt);
    }
}
