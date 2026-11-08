use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, DomainEvent, Message,
    ProjectId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision, Store, StoreError,
    TaskId, Timestamp, TransactionBehavior, WakeId, append_event, current_human_control_revision,
    params, parse_id, routine, seat_view,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// Result of a direct Generate admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerateAdmission {
    pub receipt: CommitReceipt,
    pub context: RunContext,
    pub attempt: AttemptId,
}

/// Pinned wake input required to admit its linked work and consume the wake atomically.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub input: ArtifactRef,
    pub expected_source_queue_item: Option<hull_core::QueueItemId>,
}

/// Optional inputs persisted as part of the Generate admission transaction.
#[derive(Clone, Copy, Debug, Default)]
pub struct GenerateAdmissionOptions<'a> {
    pub selection: Option<&'a super::SeatModelAdmission>,
    pub wake: Option<&'a WakeGenerateAdmission>,
    pub initial_user_turn: Option<&'a Message>,
}

impl Store {
    /// Atomically admits a Generate command with any applicable route, wake, or initial-turn data.
    ///
    /// # Errors
    /// Returns a typed validation/database error when the run cannot be admitted.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<GenerateAdmission, StoreError> {
        let GenerateAdmissionOptions {
            selection,
            wake,
            initial_user_turn,
        } = options;

        self.with_connection(|connection| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let project_text: Option<String> = transaction
            .query_row(
                "SELECT project_id FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(project_text) = project_text else {
            return Err(StoreError::TaskNotFound);
        };
        if parse_id::<ProjectId>(&project_text)? != scope.project() {
            return Err(StoreError::ProjectNotFound);
        }
        seat_view::ensure_automatic_admission(
            &transaction,
            scope.project(),
            owner,
            Timestamp::now(),
        )?;
        let source_queue_item = super::run_state::execution_source_queue_item_id(
            &transaction,
            task,
            owner,
        )?;
        let human_control_revision =
            current_human_control_revision(&transaction, scope.project(), owner)?;
        if let Some(wake) = wake {
            seat_view::ensure_project_active(&transaction, scope.project())?;
            let wake_row: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT task_id,target_seat,state FROM wake_intents
                     WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL
                       AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
                    params![
                        wake.wake.to_string(),
                        scope.project().to_string(),
                        Timestamp::now().as_utc().to_rfc3339(),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((wake_task, target, state)) = wake_row else {
                return Err(StoreError::WakeNotEligible);
            };
            if state != "pending"
                || parse_id::<TaskId>(&wake_task)? != task
                || parse_id::<SeatId>(&target)? != owner
                || source_queue_item != wake.expected_source_queue_item
            {
                return Err(StoreError::WakeNotEligible);
            }
            let pin: Option<String> = transaction
                .query_row(
                    "SELECT artifact_json FROM work_execution_inputs
                     WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), scope.project().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(artifact_json) = pin else {
                return Err(StoreError::WorkExecutionInputNotFound);
            };
            let artifact: ArtifactRef = serde_json::from_str(&artifact_json)?;
            if artifact != wake.input
                || !sources.iter().any(|source| {
                    source.path == artifact.path && source.content_hash == artifact.content_hash
                })
            {
                return Err(StoreError::WorkExecutionInputChanged);
            }
        }
        let run_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
            [run.to_string()],
            |row| row.get(0),
        )?;
        if run_exists {
            return Err(StoreError::InvalidTransition);
        }

        if let Some(seat_model_admission) = selection {
            super::seat_model::validate_admission(
                &transaction,
                scope.project(),
                owner,
                seat_model_admission,
                &sources,
            )?;
            super::seat_model::apply_pending_for_admission(
                &transaction,
                scope.project(),
                owner,
                seat_model_admission,
                command_id,
            )?;
        }

        let context = RunContext::new(run, task, *scope, owner, sources);
        transaction.execute(
            "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,source_queue_item_id,human_control_revision) VALUES(?1,?2,?3,?4,'running',?5,?6,?7)",
            params![
                run.to_string(),
                scope.project().to_string(),
                task.to_string(),
                serde_json::to_string(&context)?,
                owner.to_string(),
                source_queue_item.map(|item| item.to_string()),
                i64::try_from(human_control_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            ],
        )?;
        routine::occurrence_started(&transaction, scope.project(), task, run, Timestamp::now())?;
        if let Some(wake) = wake {
            let changed = transaction.execute(
                "UPDATE wake_intents SET state='delivered', attempts=attempts+1
                 WHERE id=?1 AND project_id=?2 AND state='pending'",
                params![
                    wake.wake.to_string(),
                    scope.project().to_string(),
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::WakeNotEligible);
            }
        }
        let cursor = append_event(
            &transaction,
            scope,
            AggregateId::Run(run),
            1,
            command_id,
            Actor::Seat(owner),
            DomainEvent::RunTransitioned {
                run,
                state: RunState::Running,
            },
        )?;
        let mut last_cursor = cursor;
        if let Some(message) = initial_user_turn {
            let sequence = 1_u64;
            let sequence_sql = i64::try_from(sequence)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            transaction.execute(
                "INSERT INTO transcripts (run_id, sequence, attempt_id, message_json) VALUES (?1, ?2, ?3, ?4)",
                params![run.to_string(), sequence_sql, attempt.to_string(), serde_json::to_string(message)?],
            )?;
            last_cursor = append_event(
                &transaction,
                scope,
                AggregateId::Run(run),
                super::next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::TranscriptCommitted {
                    run,
                    message: message.clone(),
                    sequence,
                },
            )?;
        }
        let receipt = CommitReceipt {
            command_id,
            first_cursor: Some(cursor),
            last_cursor: Some(last_cursor),
            task: Some(task),
            queue_item: None,
        };
        transaction.commit()?;
        Ok(GenerateAdmission {
            receipt,
            context,
            attempt,
        })
        })
    }
}
