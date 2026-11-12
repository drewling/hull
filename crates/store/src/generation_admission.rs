use super::{
    ArtifactRef, CommandId, CommitReceipt, Message, NewRun, RunContext, SeatId, Store, StoreError,
    TaskId, Timestamp, TransactionBehavior, WakeId, append_run_event, params, parse_id, seat_view,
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
    pub expected_source_task: Option<hull_core::TaskId>,
}

/// Optional inputs persisted as part of the Generate admission transaction.
#[derive(Clone, Copy, Debug, Default)]
pub struct GenerateAdmissionOptions<'a> {
    pub selection: Option<&'a super::SeatModelAdmission>,
    pub wake: Option<&'a WakeGenerateAdmission>,
    pub initial_user_turn: Option<&'a Message>,
    /// A saved seat message consumed atomically with its first admitted turn.
    pub pending_message: Option<&'a crate::PendingMessage>,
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
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<GenerateAdmission, StoreError> {
        let GenerateAdmissionOptions {
            selection,
            wake,
            initial_user_turn,
            pending_message,
        } = options;
        let owner = run.seat;
        let project_task = match run.target {
            RunTarget::Project { project, task } => Some((project, task)),
            RunTarget::Host => None,
        };

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(pending) = pending_message {
                if let Some((project, task)) = pending.work {
                    let pin: Option<(Option<i64>, Option<String>)> = transaction.query_row(
                        "SELECT execution_input_revision, execution_input_json FROM tasks WHERE id=?1 AND project_id=?2",
                        params![task.to_string(), project.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    ).optional()?;
                    match pin {
                        Some((Some(revision), Some(pin))) => {
                            let artifact: ArtifactRef = serde_json::from_str(&pin)?;
                            let message = initial_user_turn.ok_or(StoreError::InvalidTransition)?;
                            let bytes = serde_json::to_vec(&hull_core::WorkExecutionInputV1 {
                                version: 1,
                                messages: vec![message.clone()],
                            })?;
                            if revision != 1 || artifact.content_hash != hull_core::ContentHash::sha256(&bytes) {
                                return Err(StoreError::WorkExecutionInputChanged);
                            }
                        }
                        Some((None, None)) => {}
                        _ => return Err(StoreError::InvalidTransition),
                    }
                }
                consume_pending_message(&transaction, run, pending, initial_user_turn)?;
            }
            if let (Some(wake), Some((project, task))) = (wake, project_task) {
                admit_wake(&transaction, wake, project, task, owner)?;
            }
            if let (Some(seat_model_admission), Some((project, _))) = (selection, project_task) {
                super::seat_model::validate_admission(
                    &transaction,
                    project,
                    owner,
                    seat_model_admission,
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

/// Consumes only the exact pinned message and rolls back with its admission on any error.
fn consume_pending_message(
    transaction: &rusqlite::Transaction<'_>,
    run: &NewRun,
    pending: &crate::PendingMessage,
    initial_user_turn: Option<&Message>,
) -> Result<(), StoreError> {
    let project_task = match run.target {
        RunTarget::Project { project, task } => Some((project, task)),
        RunTarget::Host => None,
    };
    if pending.seat != run.seat
        || pending.work != project_task
        || initial_user_turn.is_none_or(|message| {
            message.id() != pending.id || message.role() != hull_core::Role::User
        })
    {
        return Err(StoreError::InvalidTransition);
    }
    let has_pin =
        if let Some((project, task)) = pending.work {
            transaction.query_row(
            "SELECT execution_input_json IS NOT NULL FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get::<_, bool>(0),
        ).optional()?.unwrap_or(false)
        } else {
            false
        };
    if !has_pin {
        let (expected, sender) =
            super::pending_messages::framed_pending_text(transaction, pending)?;
        if initial_user_turn.is_none_or(|message| {
            message.sender_label().is_some_and(|label| label != sender)
                || !matches!(message.content(), [hull_core::ContentBlock::Text { text }] if text == &expected)
        }) {
            return Err(StoreError::InvalidTransition);
        }
    }
    let changed = transaction.execute(
        "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2 AND task_id IS ?3 AND from_seat=?4 AND text=?5 AND created_at=?6 AND EXISTS(SELECT 1 FROM seats WHERE seats.id=pending_messages.seat_id AND seats.project_id IS ?7)",
        params![pending.id.to_string(), pending.seat.to_string(), pending.work.map(|(_, task)| task.to_string()), pending.from_seat.to_string(), pending.text, seat_view::timestamp_text(pending.created_at), pending.work.map(|(project, _)| project.to_string())],
    )?;
    if changed != 1 {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

/// Checks that a pending wake is for this task and seat and that its pinned input is unchanged.
fn admit_wake(
    transaction: &rusqlite::Transaction<'_>,
    wake: &WakeGenerateAdmission,
    project: hull_core::ProjectId,
    task: TaskId,
    owner: SeatId,
) -> Result<(), StoreError> {
    seat_view::ensure_project_active(transaction, project)?;
    let source_task = super::runs::execution_source_task_id(transaction, task, owner)?;
    let wake_row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT task_id,target_seat,state FROM wake_intents
             WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL
               AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
            params![
                wake.wake.to_string(),
                project.to_string(),
                Timestamp::now().to_string(),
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
        || source_task != wake.expected_source_task
    {
        return Err(StoreError::WakeNotEligible);
    }
    let pin: Option<String> = transaction
        .query_row(
            "SELECT execution_input_json FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let artifact: ArtifactRef =
        serde_json::from_str(&pin.ok_or(StoreError::WorkExecutionInputNotFound)?)?;
    if artifact != wake.input {
        return Err(StoreError::WorkExecutionInputChanged);
    }
    Ok(())
}
