#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, AttemptRouteSnapshot, AttemptState, ProjectRelativePath, QueueItemId,
        RunContext, RunState, SourceRevision, TaskId,
    };
    use tempfile::TempDir;

    struct CompletedSource {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        owner: OwnerFence,
    }

    #[allow(clippy::too_many_lines)]
    fn completed_source() -> CompletedSource {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Manual compaction")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Source work",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let owner = store
            .acquire_owner(
                project,
                seat,
                "manual-compaction-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let revision = SourceRevision::new(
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
                    owner,
                    vec![revision.clone()],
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
                    source_revision: revision,
                    credential_ref: None,
                },
                owner,
            )
            .unwrap();
        store
            .commit_transcript(
                CommandId::new(),
                run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/one.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript one"),
                    media_type: Some("application/json".to_owned()),
                },
                0,
                owner,
            )
            .unwrap();
        store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                owner,
            )
            .unwrap();
        store
            .transition_run(CommandId::new(), run, RunState::Completed, owner)
            .unwrap();
        CompletedSource {
            _directory: directory,
            store,
            project,
            seat,
            task,
            run,
            attempt,
            owner,
        }
    }

    fn manual_request(source: &CompletedSource) -> ManualContextCheckpointRequest {
        let now = Timestamp::from_utc(chrono::Utc::now());
        let captured = source
            .store
            .manual_context_checkpoint_source(source.project, source.seat, source.owner, now)
            .unwrap();
        let intent = ManualContextCheckpointIntent {
            command_id: CommandId::new(),
            project: source.project,
            seat: source.seat,
            stable_request_fingerprint: ContentHash::sha256(b"user summary instruction"),
        };
        ManualContextCheckpointRequest::from_source_snapshot(
            &captured,
            ManualContextCheckpointRequestInput {
                intent,
                owner: source.owner,
                expected_revision: 0,
                expected_parent: None,
                covered_message_count: 1,
                covered_through: Some(MessageId::new()),
                source_prefix_hash: ContentHash::sha256(b"covered transcript prefix"),
                format_version: 1,
                summary_version: 1,
                now,
            },
        )
        .unwrap()
    }

    #[test]
    fn manual_checkpoint_preflights_then_replays_receipt_before_rechecking_owner() {
        let source = completed_source();
        let mut request = manual_request(&source);
        let intent = request.intent();
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&intent)
                .unwrap(),
            None
        );
        assert_eq!(
            source
                .store
                .preflight_manual_context_checkpoint(&request)
                .unwrap(),
            None
        );
        let receipt = source
            .store
            .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                request: request.clone(),
                checkpoint_hash: ContentHash::sha256(b"summary artifact"),
            })
            .unwrap();
        assert_eq!(receipt.revision, 1);
        assert_eq!(receipt.source_run, source.run);
        assert_eq!(receipt.source_attempt, source.attempt);
        assert_eq!(
            source
                .store
                .with_connection(|connection| {
                    connection
                        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                            row.get::<_, i64>(0)
                        })
                        .map_err(StoreError::from)
                })
                .unwrap(),
            0
        );
        assert_eq!(
            source
                .store
                .manual_context_checkpoint_admissions(source.project, source.seat)
                .unwrap(),
            vec![receipt.clone()]
        );

        request.owner.generation = Generation::new(99).unwrap();
        request.source_event_cursor = EventCursor::new(request.source_event_cursor.get() + 1);
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&intent)
                .unwrap(),
            Some(receipt.clone()),
            "stable receipt replays before validating changed source or owner fields"
        );
        let mut changed_intent = intent;
        changed_intent.stable_request_fingerprint =
            ContentHash::sha256(b"different user instruction");
        assert!(matches!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&changed_intent),
            Err(StoreError::CommandPayloadConflict)
        ));
        let events = source
            .store
            .events_after(source.project, EventCursor::new(0), 100)
            .unwrap();
        assert_eq!(
            events
                .events
                .iter()
                .filter(|event| matches!(
                    event.event,
                    DomainEvent::ContextCheckpointManuallyAdmitted { .. }
                ))
                .count(),
            1
        );
    }

    #[test]
    fn manual_checkpoint_admission_appends_summary_transcript_atomically() {
        let source = completed_source();
        let request = manual_request(&source);
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new("transcript/manual-summary.json").unwrap(),
            content_hash: ContentHash::sha256(b"summary artifact"),
            media_type: Some("application/json".to_owned()),
        };
        let checkpoint_hash = ContentHash::sha256(b"checkpoint artifact");
        let admission = AdmitManualContextCheckpointInput {
            request: request.clone(),
            checkpoint_hash: checkpoint_hash.clone(),
        };
        let summary = ManualContextCheckpointTranscriptSummary {
            command_id: CommandId::new(),
            artifact: artifact.clone(),
            sequence: 1,
        };
        let receipt = source
            .store
            .admit_manual_context_checkpoint_with_summary(admission, summary)
            .unwrap();

        assert_eq!(receipt.revision, 1);
        let transcripts = source.store.transcripts_for_run(source.run).unwrap();
        assert_eq!(transcripts.len(), 2);
        assert_eq!(transcripts[1].sequence, 1);
        assert_eq!(transcripts[1].artifact, artifact);

        let invalid_source = completed_source();
        let invalid = invalid_source
            .store
            .admit_manual_context_checkpoint_with_summary(
                AdmitManualContextCheckpointInput {
                    request: manual_request(&invalid_source),
                    checkpoint_hash: ContentHash::sha256(b"rejected checkpoint"),
                },
                ManualContextCheckpointTranscriptSummary {
                    command_id: CommandId::new(),
                    artifact: ArtifactRef {
                        path: ProjectRelativePath::new("transcript/rejected-summary.json").unwrap(),
                        content_hash: ContentHash::sha256(b"rejected summary"),
                        media_type: Some("application/json".to_owned()),
                    },
                    sequence: 99,
                },
            );
        assert!(matches!(invalid, Err(StoreError::RevisionConflict)));
        assert_eq!(
            invalid_source
                .store
                .transcripts_for_run(invalid_source.run)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            invalid_source
                .store
                .manual_context_checkpoint_admissions(invalid_source.project, invalid_source.seat)
                .unwrap(),
            Vec::new()
        );
        let events = invalid_source
            .store
            .events_after(invalid_source.project, EventCursor::new(0), 100)
            .unwrap();
        assert!(!events.events.iter().any(|event| matches!(
            event.event,
            DomainEvent::ContextCheckpointManuallyAdmitted { .. }
        )));
    }

    #[test]
    fn manual_checkpoint_rechecks_source_snapshot_after_preflight() {
        let source = completed_source();
        let request = manual_request(&source);
        assert_eq!(
            source
                .store
                .preflight_manual_context_checkpoint(&request)
                .unwrap(),
            None
        );

        source
            .store
            .commit_transcript(
                CommandId::new(),
                source.run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/two.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript two"),
                    media_type: Some("application/json".to_owned()),
                },
                1,
                source.owner,
            )
            .unwrap();

        assert!(matches!(
            source
                .store
                .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                    request,
                    checkpoint_hash: ContentHash::sha256(b"stale summary"),
                },),
            Err(StoreError::RevisionConflict)
        ));
        assert_eq!(
            source
                .store
                .manual_context_checkpoint_admissions(source.project, source.seat)
                .unwrap(),
            Vec::<ManualContextCheckpointAdmission>::new()
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn completed_intervening_run_invalidates_manual_checkpoint_preflight() {
        let source = completed_source();
        let mut request = manual_request(&source);
        assert_eq!(
            source
                .store
                .preflight_manual_context_checkpoint(&request)
                .unwrap(),
            None
        );

        let revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        source
            .store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    source.task,
                    Scope::new(source.project, None, None).unwrap(),
                    source.owner,
                    vec![revision.clone()],
                ),
            )
            .unwrap();
        let attempt = AttemptId::new();
        source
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
                source.owner,
            )
            .unwrap();
        source
            .store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                source.owner,
            )
            .unwrap();
        source
            .store
            .transition_run(CommandId::new(), run, RunState::Completed, source.owner)
            .unwrap();

        assert!(matches!(
            source
                .store
                .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                    request: request.clone(),
                    checkpoint_hash: ContentHash::sha256(b"stale summary"),
                },),
            Err(StoreError::RevisionConflict)
        ));

        // Reproduce the old caller behavior: take the new cursor after the source snapshot.
        request.source_event_cursor = source
            .store
            .seat_view_snapshot(source.project, 1)
            .unwrap()
            .cursor;
        assert!(matches!(
            source
                .store
                .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                    request,
                    checkpoint_hash: ContentHash::sha256(b"stale summary"),
                },),
            Err(StoreError::InvalidTransition)
        ));
    }

    #[test]
    fn manual_checkpoint_scope_is_validated_before_receipt_replay() {
        let source = completed_source();
        let request = manual_request(&source);
        let receipt = source
            .store
            .admit_manual_context_checkpoint(AdmitManualContextCheckpointInput {
                request: request.clone(),
                checkpoint_hash: ContentHash::sha256(b"summary artifact"),
            })
            .unwrap();
        let other_project = ProjectId::new();
        let other_seat = SeatId::new();
        source
            .store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        source
            .store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other",
                "worker",
            )
            .unwrap();
        let mut foreign_scope = request.intent();
        foreign_scope.seat = other_seat;
        let replay = source
            .store
            .lookup_manual_context_checkpoint_receipt(&foreign_scope);
        assert!(
            matches!(replay, Err(StoreError::SeatNotFound)),
            "{replay:?}"
        );
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request.intent())
                .unwrap(),
            Some(receipt)
        );
    }
}
use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, ContentHash, ContextTranscriptSnapshot,
    DomainEvent, EventCursor, Generation, OwnerFence, ProjectId, RunId, Scope, SeatId, Store,
    StoreError, Timestamp, TranscriptRecord, append_event, is_queue_less_execution_task,
    next_aggregate_version, parse_id, payload_hash, replay_receipt, save_receipt, validate_fence,
};
use hull_core::{AttemptRouteSnapshot, MessageId, TaskId};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Stable identity of a user-requested manual checkpoint, available before source capture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualContextCheckpointIntent {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub stable_request_fingerprint: ContentHash,
}

/// One coherent Store snapshot of the selected completed source and project event cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualContextCheckpointSourceSnapshot {
    project: ProjectId,
    seat: SeatId,
    source_run: RunId,
    source_attempt: AttemptId,
    source_attempt_owner: OwnerFence,
    source_attempt_route: AttemptRouteSnapshot,
    transcript_records: Vec<TranscriptRecord>,
    chat_history_sources: Vec<ChatHistorySource>,
    transcript_snapshot: ContextTranscriptSnapshot,
    event_cursor: EventCursor,
}

/// One completed queue-less chat task's authored input and transcript artifacts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatHistorySource {
    input: ArtifactRef,
    transcripts: Vec<TranscriptRecord>,
}

impl ChatHistorySource {
    #[must_use]
    pub fn input(&self) -> &ArtifactRef {
        &self.input
    }

    #[must_use]
    pub fn transcripts(&self) -> &[TranscriptRecord] {
        &self.transcripts
    }
}

impl ManualContextCheckpointSourceSnapshot {
    #[must_use]
    pub fn project(&self) -> ProjectId {
        self.project
    }

    #[must_use]
    pub fn seat(&self) -> SeatId {
        self.seat
    }

    #[must_use]
    pub fn source_run(&self) -> RunId {
        self.source_run
    }

    #[must_use]
    pub fn source_attempt(&self) -> AttemptId {
        self.source_attempt
    }

    #[must_use]
    pub fn source_attempt_owner(&self) -> OwnerFence {
        self.source_attempt_owner
    }

    #[must_use]
    pub fn source_attempt_route(&self) -> &AttemptRouteSnapshot {
        &self.source_attempt_route
    }

    #[must_use]
    pub fn transcript_records(&self) -> &[TranscriptRecord] {
        &self.transcript_records
    }

    /// Authored messages and transcript records from completed queue-less chat tasks for this seat.
    #[must_use]
    pub fn chat_history_sources(&self) -> &[ChatHistorySource] {
        &self.chat_history_sources
    }

    #[must_use]
    pub fn transcript_snapshot(&self) -> &ContextTranscriptSnapshot {
        &self.transcript_snapshot
    }
}

/// Values needed to build a request from one Store-captured source snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualContextCheckpointRequestInput {
    pub intent: ManualContextCheckpointIntent,
    pub owner: OwnerFence,
    pub expected_revision: u64,
    pub expected_parent: Option<ContentHash>,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub format_version: u32,
    pub summary_version: u32,
    pub now: Timestamp,
}

/// Stable request to admit a summary of a completed, same-seat source transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualContextCheckpointRequest {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub owner: OwnerFence,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub expected_revision: u64,
    pub expected_parent: Option<ContentHash>,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    /// Project event cursor captured with the source snapshot, preventing intervening run churn.
    pub source_event_cursor: EventCursor,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub stable_request_fingerprint: ContentHash,
    pub format_version: u32,
    pub summary_version: u32,
    pub now: Timestamp,
    source_pin: ManualContextCheckpointSourcePin,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ManualContextCheckpointSourcePin {
    project: ProjectId,
    seat: SeatId,
    source_run: RunId,
    source_attempt: AttemptId,
    source_high_water: Option<u64>,
    source_transcript_fingerprint: ContentHash,
    source_event_cursor: EventCursor,
}

impl ManualContextCheckpointRequest {
    /// Builds an admission request whose source fields are pinned to a Store-captured snapshot.
    ///
    /// # Errors
    /// Returns `InvalidTransition` when the intent project or seat does not match the snapshot.
    pub fn from_source_snapshot(
        source: &ManualContextCheckpointSourceSnapshot,
        input: ManualContextCheckpointRequestInput,
    ) -> Result<Self, StoreError> {
        if input.intent.project != source.project || input.intent.seat != source.seat {
            return Err(StoreError::InvalidTransition);
        }
        let transcript_snapshot = &source.transcript_snapshot;
        Ok(Self {
            command_id: input.intent.command_id,
            project: input.intent.project,
            seat: input.intent.seat,
            owner: input.owner,
            source_run: source.source_run,
            source_attempt: source.source_attempt,
            expected_revision: input.expected_revision,
            expected_parent: input.expected_parent,
            source_high_water: transcript_snapshot.high_water,
            source_transcript_fingerprint: transcript_snapshot.fingerprint.clone(),
            source_event_cursor: source.event_cursor,
            covered_message_count: input.covered_message_count,
            covered_through: input.covered_through,
            source_prefix_hash: input.source_prefix_hash,
            stable_request_fingerprint: input.intent.stable_request_fingerprint,
            format_version: input.format_version,
            summary_version: input.summary_version,
            now: input.now,
            source_pin: ManualContextCheckpointSourcePin {
                project: source.project,
                seat: source.seat,
                source_run: source.source_run,
                source_attempt: source.source_attempt,
                source_high_water: transcript_snapshot.high_water,
                source_transcript_fingerprint: transcript_snapshot.fingerprint.clone(),
                source_event_cursor: source.event_cursor,
            },
        })
    }

    fn intent(&self) -> ManualContextCheckpointIntent {
        ManualContextCheckpointIntent {
            command_id: self.command_id,
            project: self.project,
            seat: self.seat,
            stable_request_fingerprint: self.stable_request_fingerprint.clone(),
        }
    }
}

/// Result-only artifact content supplied after the summary has been written and verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmitManualContextCheckpointInput {
    pub request: ManualContextCheckpointRequest,
    pub checkpoint_hash: ContentHash,
}

/// Transcript artifact to append atomically with a manual checkpoint admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualContextCheckpointTranscriptSummary {
    pub command_id: CommandId,
    pub artifact: ArtifactRef,
    pub sequence: u64,
}

/// Durable command receipt for a manually requested checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ManualContextCheckpointReceipt {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub checkpoint_hash: ContentHash,
    pub parent_hash: Option<ContentHash>,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub source_event_cursor: EventCursor,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub owner_generation: Generation,
    pub format_version: u32,
    pub summary_version: u32,
    pub cursor: EventCursor,
}

/// Alias used by startup consumers when merging manual and run-based admissions.
pub type ManualContextCheckpointAdmission = ManualContextCheckpointReceipt;

impl Store {
    /// Returns completed queue-less chat history sources when the current task is also queue-less.
    ///
    /// # Errors
    /// Returns a Store error for an invalid project/seat scope or malformed persisted artifact data.
    pub fn completed_chat_history_sources(
        &self,
        project: ProjectId,
        seat: SeatId,
        current_task: TaskId,
    ) -> Result<Vec<ChatHistorySource>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let current_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [current_task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if current_project.as_deref() != Some(&project.to_string())
                || !is_queue_less_execution_task(&transaction, current_task)?
            {
                return Ok(Vec::new());
            }
            let result = load_completed_chat_history_sources(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Captures the latest completed run, attempt, transcript, and project cursor coherently.
    ///
    /// # Errors
    /// Returns an error if the seat is unavailable, the owner/control fence is stale, no completed
    /// source is available, or persisted records cannot be read.
    pub fn manual_context_checkpoint_source(
        &self,
        project: ProjectId,
        seat: SeatId,
        owner: OwnerFence,
        now: Timestamp,
    ) -> Result<ManualContextCheckpointSourceSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            validate_owner_and_no_active_run(&transaction, project, seat, owner, now)?;
            let latest: Option<(String, String, i64, String)> = transaction
                .query_row(
                    "SELECT r.id,a.attempt_id,a.owner_generation,a.route_json
                       FROM runs r
                       JOIN attempts a ON a.run_id=r.id
                      WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.owner_seat=?2
                        AND r.state='completed' AND a.state='completed'
                      ORDER BY r.rowid DESC,a.rowid DESC LIMIT 1",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((run_id, attempt_id, owner_generation, route_json)) = latest else {
                return Err(StoreError::RunNotFound);
            };
            let source_run = parse_id::<RunId>(&run_id)?;
            let source_attempt = parse_id::<AttemptId>(&attempt_id)?;
            let source_attempt_route: AttemptRouteSnapshot = serde_json::from_str(&route_json)?;
            let source_attempt_owner =
                OwnerFence {
                    seat,
                    generation: Generation::new(u64::try_from(owner_generation).map_err(
                        |source| StoreError::caused(StoreError::MalformedRecord, source),
                    )?)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                };
            let (transcript_records, transcript_snapshot) =
                super::context_compaction::load_transcript_source(&transaction, source_run)?;
            let chat_history_sources =
                load_completed_chat_history_sources(&transaction, project, seat)?;
            let cursor: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let event_cursor = EventCursor::new(
                u64::try_from(cursor)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            );
            transaction.commit()?;
            Ok(ManualContextCheckpointSourceSnapshot {
                project,
                seat,
                source_run,
                source_attempt,
                source_attempt_owner,
                source_attempt_route,
                transcript_records,
                chat_history_sources,
                transcript_snapshot,
                event_cursor,
            })
        })
    }

    /// Looks up a stable command receipt before source capture or provider work.
    ///
    /// # Errors
    /// Returns an error for invalid project/seat scope, a conflicting command payload, or malformed
    /// persisted records.
    pub fn lookup_manual_context_checkpoint_receipt(
        &self,
        intent: &ManualContextCheckpointIntent,
    ) -> Result<Option<ManualContextCheckpointReceipt>, StoreError> {
        let hash = intent_hash(intent)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, intent.project, intent.seat)?;
            replay_receipt(&transaction, intent.command_id, &hash)
        })
    }

    /// Validates a snapshot-bound request before provider work, replaying a concurrent receipt.
    ///
    /// # Errors
    /// Returns an error for invalid scope, a conflicting receipt, a source snapshot mismatch, a
    /// stale owner or revision, human-control restrictions, or malformed records.
    pub fn preflight_manual_context_checkpoint(
        &self,
        request: &ManualContextCheckpointRequest,
    ) -> Result<Option<ManualContextCheckpointReceipt>, StoreError> {
        validate_shape(request)?;
        let hash = request_hash(request)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, request.project, request.seat)?;
            if let Some(receipt) = replay_receipt(&transaction, request.command_id, &hash)? {
                return Ok(Some(receipt));
            }
            validate_source_pin(request)?;
            validate_admission(&transaction, request)?;
            Ok(None)
        })
    }

    /// Atomically admits a manually requested checkpoint and its event and command receipt.
    ///
    /// # Errors
    /// Returns an error for an invalid permit, conflicting receipt, stale owner/source/revision,
    /// restricted human-control state, or failed persistence.
    #[allow(clippy::needless_pass_by_value)]
    pub fn admit_manual_context_checkpoint(
        &self,
        input: AdmitManualContextCheckpointInput,
    ) -> Result<ManualContextCheckpointReceipt, StoreError> {
        self.admit_manual_context_checkpoint_inner(&input, None)
    }

    /// Atomically admits a manual checkpoint and appends its transcript summary.
    /// The original admission API remains available for existing callers.
    ///
    /// # Errors
    /// Returns an error for an invalid permit, conflicting receipt, stale owner/source/revision,
    /// an invalid transcript sequence, restricted human-control state, or failed persistence.
    #[allow(clippy::needless_pass_by_value)]
    pub fn admit_manual_context_checkpoint_with_summary(
        &self,
        input: AdmitManualContextCheckpointInput,
        summary: ManualContextCheckpointTranscriptSummary,
    ) -> Result<ManualContextCheckpointReceipt, StoreError> {
        self.admit_manual_context_checkpoint_inner(&input, Some(&summary))
    }

    fn admit_manual_context_checkpoint_inner(
        &self,
        input: &AdmitManualContextCheckpointInput,
        summary: Option<&ManualContextCheckpointTranscriptSummary>,
    ) -> Result<ManualContextCheckpointReceipt, StoreError> {
        let request = &input.request;
        validate_shape(request)?;
        let hash = request_hash(request)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, request.project, request.seat)?;
            if let Some(receipt) = replay_receipt(&transaction, request.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_source_pin(request)?;
            validate_admission(&transaction, request)?;
            let current: Option<i64> = transaction.query_row(
                "SELECT MAX(revision) FROM context_compaction_checkpoints WHERE project_id=?1 AND seat_id=?2",
                params![request.project.to_string(), request.seat.to_string()], |row| row.get(0))?;
            let revision = current.unwrap_or(0).checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let scope = Scope::new(request.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let aggregate_version = next_aggregate_version(&transaction, "seat", &request.seat.to_string())?;
            let cursor = append_event(
                &transaction, &scope, AggregateId::Seat(request.seat), aggregate_version,
                request.command_id, Actor::User,
                DomainEvent::ContextCheckpointManuallyAdmitted {
                    revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    checkpoint_hash: input.checkpoint_hash.clone(),
                    parent_hash: request.expected_parent.clone(),
                    source_run: request.source_run,
                    source_attempt: request.source_attempt,
                },
            )?;
            let receipt = ManualContextCheckpointReceipt {
                command_id: request.command_id, project: request.project, seat: request.seat,
                revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                checkpoint_hash: input.checkpoint_hash.clone(), parent_hash: request.expected_parent.clone(),
                source_run: request.source_run, source_attempt: request.source_attempt,
                source_high_water: request.source_high_water,
                source_transcript_fingerprint: request.source_transcript_fingerprint.clone(),
                source_event_cursor: request.source_event_cursor,
                covered_message_count: request.covered_message_count, covered_through: request.covered_through,
                source_prefix_hash: request.source_prefix_hash.clone(), owner_generation: request.owner.generation,
                format_version: request.format_version, summary_version: request.summary_version, cursor,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.execute(
                "INSERT INTO context_compaction_checkpoints(
                    project_id,seat_id,revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                    manual_command_id,source_run,source_attempt,source_high_water,source_transcript_fingerprint,
                    covered_message_count,covered_through,source_prefix_hash,owner_generation,format_version,summary_version)
                 VALUES(?1,?2,?3,?4,?5,NULL,NULL,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![request.project.to_string(), request.seat.to_string(), revision,
                    input.checkpoint_hash.to_string(), request.expected_parent.as_ref().map(ToString::to_string),
                    request.command_id.to_string(), request.source_run.to_string(), request.source_attempt.to_string(),
                    request.source_high_water.map(i64::try_from).transpose().map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    request.source_transcript_fingerprint.to_string(), i64::try_from(request.covered_message_count).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    request.covered_through.map(|id| id.to_string()), request.source_prefix_hash.to_string(),
                    i64::try_from(request.owner.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::from(request.format_version), i64::from(request.summary_version)])?;
            if let Some(summary) = &summary {
                append_manual_summary_transcript(&transaction, request, summary)?;
            }
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Lists persisted, currently valid manual checkpoint receipts for a project seat.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the seat does not belong to the project and a database or
    /// malformed-receipt error if persisted admission data cannot be read.
    pub fn manual_context_checkpoint_admissions(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ManualContextCheckpointAdmission>, StoreError> {
        self.with_connection(|connection| {
            validate_project_seat(connection, project, seat)?;
            let mut statement = connection.prepare(
                "SELECT r.receipt_json FROM context_compaction_checkpoints c
                 JOIN receipts r ON r.command_id=c.manual_command_id
                 WHERE c.project_id=?1 AND c.seat_id=?2
                   AND NOT EXISTS (
                       SELECT 1 FROM context_compaction_checkpoint_invalidations i
                        WHERE i.project_id=c.project_id AND i.seat_id=c.seat_id
                          AND i.checkpoint_revision=c.revision)
                 ORDER BY c.revision",
            )?;
            let rows = statement
                .query_map(params![project.to_string(), seat.to_string()], |row| {
                    row.get::<_, String>(0)
                })?;
            rows.map(|row| {
                serde_json::from_str(&row?)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .collect()
        })
    }
}

fn load_completed_chat_history_sources(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<Vec<ChatHistorySource>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT r.id,t.id,wi.artifact_json
           FROM runs r
           JOIN tasks t ON t.id=r.task_id
           JOIN work_execution_inputs wi ON wi.task_id=t.id AND wi.project_id=r.project_id
          WHERE r.project_id=?1 AND r.owner_seat=?2
            AND r.state='completed'
          ORDER BY r.rowid",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut sources: Vec<ChatHistorySource> = Vec::new();
    let mut task_sources: std::collections::HashMap<TaskId, usize> =
        std::collections::HashMap::new();
    for row in rows {
        let (run_id, task_id, artifact_json) = row?;
        let task = parse_id::<TaskId>(&task_id)?;
        if !is_queue_less_execution_task(transaction, task)? {
            continue;
        }
        let run = parse_id::<RunId>(&run_id)?;
        let (transcripts, _) = super::context_compaction::load_transcript_source(transaction, run)?;
        if let Some(source_index) = task_sources.get(&task).copied() {
            sources
                .get_mut(source_index)
                .ok_or(StoreError::MalformedRecord)?
                .transcripts
                .extend(transcripts);
        } else {
            let source_index = sources.len();
            task_sources.insert(task, source_index);
            sources.push(ChatHistorySource {
                input: serde_json::from_str(&artifact_json).map_err(StoreError::from)?,
                transcripts,
            });
        }
    }
    Ok(sources)
}

fn validate_shape(request: &ManualContextCheckpointRequest) -> Result<(), StoreError> {
    if request.owner.seat != request.seat
        || request.covered_message_count == 0
        || request.covered_message_count > i64::MAX as u64
        || request.covered_through.is_none()
        || request.expected_revision > i64::MAX as u64
        || request.format_version == 0
        || request.summary_version == 0
    {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

fn request_hash(request: &ManualContextCheckpointRequest) -> Result<ContentHash, StoreError> {
    intent_hash(&request.intent())
}

fn intent_hash(intent: &ManualContextCheckpointIntent) -> Result<ContentHash, StoreError> {
    payload_hash(
        "manual_context_checkpoint",
        &(
            intent.project,
            intent.seat,
            &intent.stable_request_fingerprint,
        ),
    )
}

fn validate_source_pin(request: &ManualContextCheckpointRequest) -> Result<(), StoreError> {
    let pin = &request.source_pin;
    if request.project != pin.project
        || request.seat != pin.seat
        || request.source_run != pin.source_run
        || request.source_attempt != pin.source_attempt
        || request.source_high_water != pin.source_high_water
        || request.source_transcript_fingerprint != pin.source_transcript_fingerprint
        || request.source_event_cursor != pin.source_event_cursor
    {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

fn validate_project_seat(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::SeatNotFound);
    }
    Ok(())
}

fn validate_admission(
    transaction: &Transaction<'_>,
    request: &ManualContextCheckpointRequest,
) -> Result<(), StoreError> {
    validate_owner_and_no_active_run(
        transaction,
        request.project,
        request.seat,
        request.owner,
        request.now,
    )?;
    let source: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT r.project_id,r.state,a.owner_seat,a.state FROM runs r JOIN attempts a ON a.run_id=r.id WHERE r.id=?1 AND a.attempt_id=?2",
            params![request.source_run.to_string(), request.source_attempt.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((project, run_state, seat, attempt_state)) = source else {
        return Err(StoreError::AttemptNotFound);
    };
    if parse_id::<ProjectId>(&project)? != request.project
        || parse_id::<SeatId>(&seat)? != request.seat
        || run_state != "completed"
        || attempt_state != "completed"
    {
        return Err(StoreError::InvalidTransition);
    }
    let (_, snapshot) =
        super::context_compaction::load_transcript_source(transaction, request.source_run)?;
    if snapshot.high_water != request.source_high_water
        || snapshot.fingerprint != request.source_transcript_fingerprint
    {
        return Err(StoreError::RevisionConflict);
    }
    let project_cursor: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
        [request.project.to_string()],
        |row| row.get(0),
    )?;
    if u64::try_from(project_cursor)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != request.source_event_cursor.get()
    {
        return Err(StoreError::RevisionConflict);
    }
    let max_revision: Option<i64> = transaction.query_row(
        "SELECT MAX(revision) FROM context_compaction_checkpoints WHERE project_id=?1 AND seat_id=?2",
        params![request.project.to_string(), request.seat.to_string()],
        |row| row.get(0),
    )?;
    if u64::try_from(max_revision.unwrap_or(0))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != request.expected_revision
    {
        return Err(StoreError::RevisionConflict);
    }
    if let Some(parent) = &request.expected_parent {
        let parent_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_compaction_checkpoints
             WHERE project_id=?1 AND seat_id=?2 AND checkpoint_hash=?3)",
            params![
                request.project.to_string(),
                request.seat.to_string(),
                parent.to_string()
            ],
            |row| row.get(0),
        )?;
        if !parent_exists {
            return Err(StoreError::RevisionConflict);
        }
    }
    Ok(())
}

fn append_manual_summary_transcript(
    transaction: &Transaction<'_>,
    request: &ManualContextCheckpointRequest,
    summary: &ManualContextCheckpointTranscriptSummary,
) -> Result<(), StoreError> {
    let expected_sequence = request
        .source_high_water
        .map_or(Some(0), |sequence| sequence.checked_add(1))
        .ok_or(StoreError::LimitExceeded)?;
    if summary.sequence != expected_sequence {
        return Err(StoreError::RevisionConflict);
    }
    let sequence = i64::try_from(summary.sequence)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    transaction.execute(
        "INSERT INTO transcripts(run_id,sequence,artifact_json) VALUES(?1,?2,?3)",
        params![
            request.source_run.to_string(),
            sequence,
            serde_json::to_string(&summary.artifact)?
        ],
    )?;
    let scope = Scope::new(request.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
    append_event(
        transaction,
        &scope,
        AggregateId::Run(request.source_run),
        next_aggregate_version(transaction, "run", &request.source_run.to_string())?,
        summary.command_id,
        Actor::Seat(request.seat),
        DomainEvent::TranscriptCommitted {
            run: request.source_run,
            artifact: summary.artifact.clone(),
            sequence: summary.sequence,
        },
    )?;
    Ok(())
}

fn validate_owner_and_no_active_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    owner: OwnerFence,
    now: Timestamp,
) -> Result<(), StoreError> {
    if owner.seat != seat {
        return Err(StoreError::WrongOwner);
    }
    validate_fence(transaction, owner)?;
    super::seat_view::ensure_automatic_admission(transaction, project, seat, now)?;
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state IN ('running','uncertain'))
         OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running')",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if active {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}
