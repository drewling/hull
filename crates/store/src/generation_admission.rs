use super::{
    ArtifactRef, CommandId, CommitReceipt, Message, NewRun, RunContext, SeatId, SourceRevision,
    Store, StoreError, TaskId, Timestamp, TransactionBehavior, WakeId, append_run_event, params,
    parse_id, seat_view,
};
use hull_core::{DomainEvent, RunTarget};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// Result of a direct Generate admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerateAdmission {
    pub receipt: CommitReceipt,
    pub context: RunContext,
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
    pub fn admit_generate(
        &self,
        command_id: CommandId,
        run: &NewRun,
        sources: &[SourceRevision],
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<GenerateAdmission, StoreError> {
        let GenerateAdmissionOptions {
            selection,
            wake,
            initial_user_turn,
        } = options;
        let owner = run.seat;
        let project_task = match run.target {
            RunTarget::Project { project, task } => Some((project, task)),
            RunTarget::Host => None,
        };
        if project_task.is_none() && (selection.is_some() || wake.is_some()) {
            return Err(StoreError::WrongOwner);
        }

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let (Some(wake), Some((project, task))) = (wake, project_task) {
                admit_wake(&transaction, wake, project, task, owner, sources)?;
            }
            if let (Some(seat_model_admission), Some((project, _))) = (selection, project_task) {
                super::seat_model::validate_admission(
                    &transaction,
                    project,
                    owner,
                    seat_model_admission,
                    sources,
                )?;
                super::seat_model::apply_pending_for_admission(
                    &transaction,
                    project,
                    owner,
                    seat_model_admission,
                    command_id,
                )?;
            }
            let (context, mut last_cursor) =
                super::runs::begin_run_in_transaction(&transaction, command_id, run)?;
            if let (Some(wake), Some((project, _))) = (wake, project_task) {
                let changed = transaction.execute(
                    "UPDATE wake_intents SET state='delivered', attempts=attempts+1
                     WHERE id=?1 AND project_id=?2 AND state='pending'",
                    params![wake.wake.to_string(), project.to_string()],
                )?;
                if changed != 1 {
                    return Err(StoreError::WakeNotEligible);
                }
            }
            if let Some(message) = initial_user_turn {
                transaction.execute(
                    "INSERT INTO transcripts(run_id,sequence,attempt,created_at,message_json)
                     VALUES(?1,1,1,?2,?3)",
                    params![
                        run.id.to_string(),
                        crate::seat_view::timestamp_text(hull_core::Timestamp::now()),
                        serde_json::to_string(message)?,
                    ],
                )?;
                last_cursor = append_run_event(
                    &transaction,
                    &context,
                    command_id,
                    DomainEvent::TranscriptCommitted {
                        run: run.id,
                        message: message.clone(),
                        sequence: 1,
                    },
                )?;
            }
            transaction.commit()?;
            Ok(GenerateAdmission {
                receipt: CommitReceipt {
                    last_cursor: Some(last_cursor),
                },
                context,
            })
        })
    }
}

/// Checks that a pending wake is for this task and seat and that its pinned input is unchanged.
fn admit_wake(
    transaction: &rusqlite::Transaction<'_>,
    wake: &WakeGenerateAdmission,
    project: hull_core::ProjectId,
    task: TaskId,
    owner: SeatId,
    sources: &[SourceRevision],
) -> Result<(), StoreError> {
    seat_view::ensure_project_active(transaction, project)?;
    let source_queue_item = super::runs::execution_source_queue_item_id(transaction, task, owner)?;
    let wake_row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT task_id,target_seat,state FROM wake_intents
             WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL
               AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
            params![
                wake.wake.to_string(),
                project.to_string(),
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
            "SELECT artifact_json FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let artifact: ArtifactRef =
        serde_json::from_str(&pin.ok_or(StoreError::WorkExecutionInputNotFound)?)?;
    if artifact != wake.input
        || !sources.iter().any(|source| {
            source.path == artifact.path && source.content_hash == artifact.content_hash
        })
    {
        return Err(StoreError::WorkExecutionInputChanged);
    }
    Ok(())
}
