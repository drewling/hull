use hull_core::{
    Actor, AttemptId, MAX_TODO_PLAN_SERIALIZED_BYTES, ProjectId, RunId, SeatId, TodoItem, TodoPlan,
    TodoPlanContent, TodoPlanError,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceSeatTodoPlanInput {
    pub seat: SeatId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
    pub expected_revision: u64,
    pub content: TodoPlanContent,
}

impl Store {
    /// Reads the plan owned by a seat or reads any authorized project plan as a trusted user.
    ///
    /// # Errors
    ///
    /// Returns an error when the actor is unauthorized, the seat is not in the project, or the
    /// stored projection is malformed.
    pub fn get_seat_todo_plan(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<TodoPlan, StoreError> {
        let authorized = match actor {
            Actor::Seat(actor_seat) => actor_seat == seat,
            Actor::User => project.is_some_and(|id| authorized_projects.contains(&id)),
            Actor::System => false,
        };
        if !authorized {
            return Err(StoreError::TodoNotAuthorized);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            let plan = load_plan(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(plan)
        })
    }

    /// Reads a target seat's plan for a live run owner.
    ///
    /// Run ownership, attempt, target scope, and plan loading share one read transaction.
    ///
    /// # Errors
    /// Returns an error for an invalid run owner or target, or a storage/projection error.
    pub fn get_seat_todo_plan_for_run_owner(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
        target_seat: SeatId,
    ) -> Result<TodoPlan, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project = validate_target(&transaction, run, attempt, owner, target_seat)?;
            let plan = load_plan(&transaction, project, target_seat)?;
            transaction.commit()?;
            Ok(plan)
        })
    }

    /// Atomically replaces one seat's todo plan.
    ///
    /// The live run and its current attempt authorize the target, and the expected plan revision
    /// is checked before any mutation.
    ///
    /// # Errors
    ///
    /// Returns an error when the plan is invalid, the run owner is invalid, the expected revision does
    /// not match, or persistence fails.
    pub fn replace_seat_todo_plan(
        &self,
        input: ReplaceSeatTodoPlanInput,
    ) -> Result<TodoPlan, StoreError> {
        input
            .content
            .validate_serialized_size()
            .map_err(|source| match source {
                TodoPlanError::SerializedPlanTooLarge => StoreError::TodoPlanTooLarge,
                source => StoreError::caused(StoreError::InvalidTodoPlan, source),
            })?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = validate_target(
                &transaction,
                input.run,
                input.attempt,
                input.owner,
                input.seat,
            )?;
            input.content.validate().map_err(|source| match source {
                TodoPlanError::SerializedPlanTooLarge => StoreError::TodoPlanTooLarge,
                source => StoreError::caused(StoreError::InvalidTodoPlan, source),
            })?;
            let current = load_plan(&transaction, project, input.seat)?;
            if current.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let plan = TodoPlan {
                project,
                seat: input.seat,
                revision,
                items: input.content.items.clone(),
            };
            transaction.execute(
                "UPDATE seats SET todo_revision=?2,todo_items_json=?3 WHERE id=?1",
                params![
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(
                        StoreError::MalformedRecord,
                        source
                    ))?,
                    serde_json::to_string(&plan.items)?,
                ],
            )?;
            transaction.commit()?;
            Ok(plan)
        })
    }
}

fn validate_target(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
    seat: SeatId,
) -> Result<Option<ProjectId>, StoreError> {
    let source = crate::runs::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &source, owner)?;
    if source.attempt != attempt {
        return Err(StoreError::WrongOwner);
    }
    crate::seat_view::validate_seat_scope(transaction, source.context.project(), owner)?;
    let project: Option<String> = transaction
        .query_row(
            "SELECT s.project_id FROM seats s LEFT JOIN projects p ON p.id=s.project_id \
             WHERE s.id=?1 AND (s.project_id IS NULL OR p.archived_at IS NULL AND p.id IS NOT NULL)",
            [seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::SeatNotFound)?;
    project.map(|id| crate::parse_id(&id)).transpose()
}

fn load_plan(
    transaction: &Transaction<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<TodoPlan, StoreError> {
    let row: Option<(i64, String)> = transaction
        .query_row(
            "SELECT todo_revision,todo_items_json FROM seats WHERE project_id IS ?1 AND id=?2",
            params![project.map(|id| id.to_string()), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (revision, items_json) = row.ok_or(StoreError::SeatNotFound)?;
    let revision = u64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if items_json.len() > MAX_TODO_PLAN_SERIALIZED_BYTES {
        return Err(StoreError::TodoPlanTooLarge);
    }
    let items = serde_json::from_str::<Vec<TodoItem>>(&items_json)?;
    let plan = TodoPlan {
        project,
        seat,
        revision,
        items,
    };
    TodoPlanContent {
        items: plan.items.clone(),
    }
    .validate()
    .map_err(|source| match source {
        TodoPlanError::SerializedPlanTooLarge => StoreError::TodoPlanTooLarge,
        source => StoreError::caused(StoreError::MalformedRecord, source),
    })?;
    Ok(plan)
}
