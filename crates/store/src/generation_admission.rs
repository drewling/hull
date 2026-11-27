use super::{
    ArtifactRef, Message, NewRun, RunContext, SeatId, Store, StoreError, TaskId, Timestamp,
    TransactionBehavior, WakeId, params, parse_id, seat_view,
};
use hull_core::{ProjectId, RunTarget};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

/// Pinned wake input required to admit its linked work and consume the wake atomically.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub target: WakeAdmissionTarget,
}

/// Input validation required when consuming a host or project continuation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WakeAdmissionTarget {
    Host {
        source_run: hull_core::RunId,
        context: String,
    },
    Project {
        input: ArtifactRef,
        expected_source_task: Option<hull_core::TaskId>,
    },
    ProjectChat {
        source_run: hull_core::RunId,
        context: String,
    },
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
        run: &NewRun,
        options: GenerateAdmissionOptions<'_>,
    ) -> Result<RunContext, StoreError> {
        self.admit_generate_with_host_mcp_scope(run, options, None)
            .map(|(context, _)| context)
    }

    /// Admits a user turn with an optional, turn-local project MCP scope. The
    /// scope does not change the Hull transcript or grant project task ownership.
    ///
    /// # Errors
    /// Returns an error if the run, turn, or selected project cannot be admitted.
    pub fn admit_generate_with_host_mcp_scope(
        &self,
        run: &NewRun,
        options: GenerateAdmissionOptions<'_>,
        host_mcp_project: Option<ProjectId>,
    ) -> Result<(RunContext, Option<ProjectId>), StoreError> {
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
            if let Some(project) = host_mcp_project {
                if project_task.is_some()
                    || wake.is_some()
                    || pending_message.is_some()
                    || !initial_user_turn.is_some_and(|message| message.role() == hull_core::Role::User)
                {
                    return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
                }
                let active: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                    [project.to_string()],
                    |row| row.get(0),
                )?;
                if !active {
                    return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
                }
            }
            if let Some(pending) = pending_message {
                let has_pin = if let Some((project, task)) = pending.work {
                    let pin: Option<(Option<i64>, Option<String>)> = transaction.query_row(
                        "SELECT execution_input_revision, execution_input_json FROM tasks WHERE id=?1 AND project_id=?2",
                        params![task.to_string(), project.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    ).optional()?;
                    match pin {
                        Some((Some(revision), Some(pin))) => {
                            let artifact: ArtifactRef = serde_json::from_str(&pin)?;
                            let message = initial_user_turn.ok_or(StoreError::Run(crate::RunErrorKind::InvalidTransition))?;
                            let bytes = serde_json::to_vec(&hull_core::WorkExecutionInputV1 {
                                version: 1,
                                messages: vec![message.clone()],
                            })?;
                            if revision != 1 || artifact.content_hash != hull_core::ContentHash::sha256(&bytes) {
                                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
                            }
                            true
                        }
                        Some((None, None)) => false,
                        _ => return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition)),
                    }
                } else {
                    false
                };
                consume_pending_message(&transaction, run, pending, initial_user_turn, has_pin)?;
            }
            if let Some(wake) = wake {
                match (&wake.target, project_task) {
                    (WakeAdmissionTarget::Project { .. }, Some((project, task))) => {
                        admit_wake(&transaction, wake, project, task, owner)?;
                    }
                    (WakeAdmissionTarget::Host { .. }, None)
                    | (WakeAdmissionTarget::ProjectChat { .. }, Some(_)) => {
                        admit_chat_wake(&transaction, wake, run, initial_user_turn)?;
                    }
                    _ => return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible)),
                }
            }
            if let Some(seat_model_admission) = selection {
                let project = project_task.map(|(project, _)| project);
                super::seat_model::validate_and_apply_admission(
                    &transaction,
                    project,
                    owner,
                    seat_model_admission,
                )?;
            }
            let context = super::runs::begin_run_in_transaction(&transaction, run)?;
            if let Some(wake) = wake {
                transaction.execute(
                    "UPDATE wake_intents SET state='delivered', attempts=attempts+1 WHERE id=?1",
                    [wake.wake.to_string()],
                )?;
            }
            if let Some(message) = initial_user_turn {
                transaction.execute(
                    "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json)
                     VALUES(?1,1,1,?2,?3,?4)",
                    params![
                        run.id.to_string(),
                        message.id().to_string(),
                        crate::seat_view::timestamp_text(hull_core::Timestamp::now()),
                        serde_json::to_string(message)?,
                    ],
                )?;
            }
            transaction.commit()?;
            Ok((context, host_mcp_project))
        })
    }
}

/// Consumes only the exact pinned message and rolls back with its admission on any error.
fn consume_pending_message(
    transaction: &rusqlite::Transaction<'_>,
    run: &NewRun,
    pending: &crate::PendingMessage,
    initial_user_turn: Option<&Message>,
    has_pin: bool,
) -> Result<(), StoreError> {
    let project_task = match run.target {
        RunTarget::Project { project, task } => Some((project, task)),
        RunTarget::Host => None,
    };
    if pending.seat != run.seat
        || pending.work != project_task
        || initial_user_turn.is_none_or(|message| {
            message.id() != pending.id
                || message.role() != hull_core::Role::User
                || message.display_text() != pending.display_text.as_deref()
        })
    {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    // Typed claims and superseded ambiguous rows must not race generic recovery.
    if !crate::pending_messages::pending_matches_triage_claim(transaction, pending)? {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    if !has_pin {
        let (expected, sender) =
            super::pending_messages::framed_pending_text(transaction, pending)?;
        if initial_user_turn.is_none_or(|message| {
            message.sender_label().is_some_and(|label| label != sender)
                || !matches!(message.content(), [hull_core::ContentBlock::Text { text }] if text == &expected)
        }) {
            return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
        }
    }
    let changed = transaction.execute(
        "DELETE FROM pending_messages WHERE id=?1 AND seat_id=?2 AND task_id IS ?3 AND from_seat=?4 AND text=?5 AND display_text IS ?6 AND created_at=?7 AND EXISTS(SELECT 1 FROM seats WHERE seats.id=pending_messages.seat_id AND seats.project_id IS ?8)",
        params![pending.id.to_string(), pending.seat.to_string(), pending.work.map(|(_, task)| task.to_string()), pending.from_seat.to_string(), pending.text, pending.display_text, seat_view::timestamp_text(pending.created_at), pending.work.map(|(project, _)| project.to_string())],
    )?;
    if changed != 1 {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    Ok(())
}

fn admit_chat_wake(
    transaction: &rusqlite::Transaction<'_>,
    wake: &WakeGenerateAdmission,
    run: &NewRun,
    initial_user_turn: Option<&Message>,
) -> Result<(), StoreError> {
    let (source_run, context) = match &wake.target {
        WakeAdmissionTarget::Host {
            source_run,
            context,
        }
        | WakeAdmissionTarget::ProjectChat {
            source_run,
            context,
        } => (source_run, context),
        WakeAdmissionTarget::Project { .. } => {
            return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
        }
    };
    let source = crate::load_run(transaction, *source_run)?;
    if source.context.target != run.target
        || source.context.owner != run.seat
        || source.source_task_id.is_some()
        || source.state != hull_core::RunState::Completed
    {
        return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
    }
    let project = source.context.project();
    let owner = run.seat;
    // Chat wakes are created only for answered decisions, not cancellation handoffs.
    let expected = format!(
        "The user answered your earlier question for this task. Use this structured response to continue the same work:\n{context}"
    );
    let message = initial_user_turn.ok_or(StoreError::Run(crate::RunErrorKind::WakeNotEligible))?;
    if message.role() != hull_core::Role::User
        || message.display_text().is_some()
        || message.sender_label().is_some()
        || message.covered_up_to().is_some()
        || !matches!(message.content(), [hull_core::ContentBlock::Text { text }] if text == &expected)
    {
        return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
    }
    seat_view::validate_seat_scope(transaction, project, owner)?;
    let valid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wake_intents w JOIN decisions d ON d.decision_id=w.decision_id
         WHERE w.id=?1 AND w.project_id IS ?7 AND w.task_id IS NULL AND w.target_seat=?2
           AND w.source_run_id=?3 AND w.state='pending' AND w.stop_reason IS NULL
           AND (w.next_attempt_at IS NULL OR w.next_attempt_at<=?4)
           AND d.project_id IS ?7 AND d.state='answered' AND d.source_run_id=w.source_run_id
           AND d.requester_seat_id=w.target_seat AND d.source_call_id IS NOT NULL
           AND w.continuation_context=?5
           AND NOT EXISTS(SELECT 1 FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE t.message_id=?6 AND r.seat_id=?2))",
        params![
            wake.wake.to_string(),
            owner.to_string(),
            source_run.to_string(),
            Timestamp::now().to_string(),
            context,
            message.id().to_string(),
            project.map(|id| id.to_string()),
        ],
        |row| row.get(0),
    )?;
    if valid {
        Ok(())
    } else {
        Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible))
    }
}

/// Checks that a pending wake is for this task and seat and that its pinned input is unchanged.
fn admit_wake(
    transaction: &rusqlite::Transaction<'_>,
    wake: &WakeGenerateAdmission,
    project: hull_core::ProjectId,
    task: TaskId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let WakeAdmissionTarget::Project {
        input,
        expected_source_task,
    } = &wake.target
    else {
        return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
    };
    seat_view::ensure_project_active(transaction, project)?;
    let source_task = super::runs::execution_source_task_id(transaction, task, owner, None)?;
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
        return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
    };
    if state != "pending"
        || parse_id::<TaskId>(&wake_task)? != task
        || parse_id::<SeatId>(&target)? != owner
        || source_task != *expected_source_task
    {
        return Err(StoreError::Run(crate::RunErrorKind::WakeNotEligible));
    }
    let pin: Option<String> = transaction
        .query_row(
            "SELECT execution_input_json FROM tasks WHERE id=?1 AND project_id=?2",
            params![task.to_string(), project.to_string()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let artifact: ArtifactRef = serde_json::from_str(&pin.ok_or(StoreError::Work(
        crate::WorkErrorKind::ExecutionInputNotFound,
    ))?)?;
    if &artifact != input {
        return Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict,
        ));
    }
    Ok(())
}
