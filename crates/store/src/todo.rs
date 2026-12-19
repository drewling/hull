use crate::{Store, StoreError};
use hull_core::{
    Actor, AttemptId, ProjectId, ReplaceSeatTodoPlanInput, RunId, SeatId, TODO_PLAN_PAGE_SIZE,
    TodoPlan, TodoPlanContent, TodoPlanCursor, TodoPlanPage,
};
use rusqlite::{Transaction, TransactionBehavior, params};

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
            return Err(StoreError::Todo(crate::TodoErrorKind::NotAuthorized));
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            if let Some(project) = project {
                crate::validate_project_exists(&transaction, project)?;
            }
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
            return Err(StoreError::Todo(crate::TodoErrorKind::NotAuthorized));
        }
        validate_cursor_scope(cursor.as_ref(), project, seat)?;
        self.with_connection(move |connection| {
            let transaction = connection.unchecked_transaction()?;
            if let Some(project) = project {
                crate::validate_project_exists(&transaction, project)?;
            }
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
            let plan =
                load_run_target_plan(&transaction, (run, attempt, owner), seat, cursor.as_ref())?;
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
        input.content.validate().map_err(|source| {
            StoreError::caused(StoreError::Todo(crate::TodoErrorKind::InvalidPlan), source)
        })?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = load_run_target_plan(
                &transaction,
                (input.run, input.attempt, input.owner),
                input.seat,
                None,
            )?;
            if current.revision != input.expected_revision {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            if let Some(new_item_ids) = input.new_item_ids {
                let current_ids = current
                    .items
                    .iter()
                    .map(|item| item.id)
                    .collect::<std::collections::HashSet<_>>();
                let new_ids = new_item_ids
                    .into_iter()
                    .collect::<std::collections::HashSet<_>>();
                if input
                    .content
                    .items
                    .iter()
                    .any(|item| !current_ids.contains(&item.id) && !new_ids.contains(&item.id))
                {
                    return Err(StoreError::caused(
                        StoreError::Todo(crate::TodoErrorKind::InvalidPlan),
                        hull_core::TodoPlanError::UnknownItemId,
                    ));
                }
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
            let plan = TodoPlan {
                project: current.project,
                seat: input.seat,
                revision,
                items: input.content.items,
            };
            transaction.execute(
                "UPDATE seats SET todo_revision=?2,todo_items_json=?3 WHERE id=?1",
                params![
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source
                    ))?,
                    serde_json::to_string(&plan.items)?,
                ],
            )?;
            transaction.commit()?;
            Ok(plan)
        })
    }

    /// Atomically changes existing items without making the caller resend the rest of the plan.
    pub fn update_seat_todo_plan(
        &self,
        input: ReplaceSeatTodoPlanInput,
    ) -> Result<TodoPlan, StoreError> {
        input.content.validate().map_err(|source| {
            StoreError::caused(StoreError::Todo(crate::TodoErrorKind::InvalidPlan), source)
        })?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = load_run_target_plan(
                &transaction,
                (input.run, input.attempt, input.owner),
                input.seat,
                None,
            )?;
            if current.revision != input.expected_revision {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            let mut items = current.items;
            for update in input.content.items {
                let Some(item) = items.iter_mut().find(|item| item.id == update.id) else {
                    return Err(StoreError::caused(
                        StoreError::Todo(crate::TodoErrorKind::InvalidPlan),
                        hull_core::TodoPlanError::UnknownItemId,
                    ));
                };
                *item = update;
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
            let plan = TodoPlan {
                project: current.project,
                seat: input.seat,
                revision,
                items,
            };
            transaction.execute(
                "UPDATE seats SET todo_revision=?2,todo_items_json=?3 WHERE id=?1",
                params![
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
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

fn load_run_target_plan(
    transaction: &Transaction<'_>,
    (run, attempt, owner): (RunId, AttemptId, SeatId),
    seat: SeatId,
    cursor: Option<&TodoPlanCursor>,
) -> Result<TodoPlan, StoreError> {
    let source = crate::runs::load_run(transaction, run)?;
    crate::runs::validate_live_run(transaction, &source, owner)?;
    if source.attempt != attempt {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    crate::seat_view::validate_seat_scope(transaction, source.context.project(), owner)?;
    let mut statement = transaction.prepare(
        "SELECT s.todo_revision, s.todo_items_json, s.project_id
         FROM seats s LEFT JOIN projects p ON p.id=s.project_id
         WHERE s.id=?1 AND (s.project_id IS NULL OR p.archived_at IS NULL AND p.id IS NOT NULL)",
    )?;
    let mut rows = statement.query([seat.to_string()])?;
    let row = rows
        .next()?
        .ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?;
    let saved_project: Option<String> = row.get(2)?;
    let project: Option<ProjectId> = saved_project.as_deref().map(crate::parse_id).transpose()?;
    validate_cursor_scope(cursor, project, seat)?;
    // Match the ordinary plan lookup, which binds the canonical project ID.
    if saved_project != project.map(|id| id.to_string()) {
        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
    }
    decode_plan(row, project, seat)
}

fn validate_cursor_scope(
    cursor: Option<&TodoPlanCursor>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<(), StoreError> {
    if cursor.is_some_and(|cursor| cursor.project != project || cursor.seat != seat) {
        return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
    }
    Ok(())
}

fn todo_plan_page(
    plan: &TodoPlan,
    cursor: Option<&TodoPlanCursor>,
) -> Result<TodoPlanPage, StoreError> {
    let total_items = u64::try_from(plan.items.len()).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let offset = if let Some(cursor) = cursor {
        if cursor.revision != plan.revision {
            return Err(StoreError::Command(
                crate::CommandErrorKind::RevisionConflict,
            ));
        }
        let offset = usize::try_from(cursor.offset)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
        if offset == 0 || offset % TODO_PLAN_PAGE_SIZE != 0 || offset >= plan.items.len() {
            return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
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
            offset: u64::try_from(end).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?,
        })
    } else {
        None
    };
    Ok(TodoPlanPage {
        project: plan.project,
        seat: plan.seat,
        revision: plan.revision,
        offset: u64::try_from(offset).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?,
        items: plan
            .items
            .get(offset..end)
            .ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?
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
    let mut statement = transaction.prepare(
        "SELECT todo_revision,todo_items_json FROM seats WHERE project_id IS ?1 AND id=?2",
    )?;
    let mut rows = statement.query(params![project.map(|id| id.to_string()), seat.to_string()])?;
    decode_plan(
        rows.next()?
            .ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?,
        project,
        seat,
    )
}

fn decode_plan(
    row: &rusqlite::Row<'_>,
    project: Option<ProjectId>,
    seat: SeatId,
) -> Result<TodoPlan, StoreError> {
    let revision: i64 = row.get(0)?;
    let items_json: String = row.get(1)?;
    let revision = u64::try_from(revision).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let content = TodoPlanContent {
        items: serde_json::from_str(&items_json)?,
    };
    content.validate().map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    Ok(TodoPlan {
        project,
        seat,
        revision,
        items: content.items,
    })
}
