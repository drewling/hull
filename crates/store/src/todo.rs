use hull_core::{
    Actor, AttemptId, MAX_TODO_PLAN_SERIALIZED_BYTES, ProjectId, RunId, SeatId,
    TODO_PLAN_PAGE_SIZE, TodoItem, TodoPlan, TodoPlanContent, TodoPlanCursor, TodoPlanError,
    TodoPlanPage,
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

    /// Reads the first or next bounded page of an authorized seat's todo plan.
    #[expect(
        clippy::too_many_arguments,
        reason = "Authorization scope, target seat, and cursor are independent inputs to this read."
    )]
    pub fn get_seat_todo_plan_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: Option<ProjectId>,
        seat: SeatId,
        cursor: Option<TodoPlanCursor>,
    ) -> Result<TodoPlanPage, StoreError> {
        let authorized = match actor {
            Actor::Seat(actor_seat) => actor_seat == seat,
            Actor::User => project.is_some_and(|id| authorized_projects.contains(&id)),
            Actor::System => false,
        };
        if !authorized {
            return Err(StoreError::TodoNotAuthorized);
        }
        validate_cursor_scope(cursor.as_ref(), project, seat)?;
        self.with_connection(move |connection| {
            let transaction = connection.unchecked_transaction()?;
            crate::seat_view::validate_seat_scope(&transaction, project, seat)?;
            let plan = load_plan(&transaction, project, seat)?;
            let page = todo_plan_page(&plan, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads a bounded target-seat plan page for a live run owner.
    #[expect(
        clippy::too_many_arguments,
        reason = "Run identity, attempt, owner, target seat, and cursor must remain explicit for reauthorization."
    )]
    pub fn get_seat_todo_plan_page_for_run_owner(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
        seat: SeatId,
        cursor: Option<TodoPlanCursor>,
    ) -> Result<TodoPlanPage, StoreError> {
        self.with_connection(move |connection| {
            let transaction = connection.unchecked_transaction()?;
            let project = validate_target(&transaction, run, attempt, owner, seat)?;
            validate_cursor_scope(cursor.as_ref(), project, seat)?;
            let plan = load_plan(&transaction, project, seat)?;
            let page = todo_plan_page(&plan, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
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

fn validate_cursor_scope(
    cursor: Option<&TodoPlanCursor>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.project != project || cursor.seat != seat) {
        return Err(StoreError::InvalidCursor);
    }
    Ok(())
}

fn todo_plan_page(
    plan: &TodoPlan,
    cursor: Option<&TodoPlanCursor>,
) -> Result<TodoPlanPage, StoreError> {
    let total_items = u64::try_from(plan.items.len())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let offset = if let Some(cursor) = cursor {
        if cursor.revision != plan.revision {
            return Err(StoreError::RevisionConflict);
        }
        let offset = usize::try_from(cursor.offset).map_err(|_| StoreError::InvalidCursor)?;
        if offset == 0 || offset % TODO_PLAN_PAGE_SIZE != 0 || offset >= plan.items.len() {
            return Err(StoreError::InvalidCursor);
        }
        offset
    } else {
        0
    };
    let end = offset
        .saturating_add(TODO_PLAN_PAGE_SIZE)
        .min(plan.items.len());
    let next_cursor = if end < plan.items.len() {
        Some(TodoPlanCursor {
            project: plan.project,
            seat: plan.seat,
            revision: plan.revision,
            offset: u64::try_from(end)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        })
    } else {
        None
    };
    Ok(TodoPlanPage {
        project: plan.project,
        seat: plan.seat,
        revision: plan.revision,
        offset: u64::try_from(offset)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        items: plan
            .items
            .get(offset..end)
            .ok_or(StoreError::InvalidCursor)?
            .to_vec(),
        total_items,
        next_cursor,
    })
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
