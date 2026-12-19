use crate::{Store, StoreError};
use hull_core::{
    Actor, AttemptId, ProjectId, ReplaceSeatTodoPlanInput, RunId, SeatId, TODO_PLAN_PAGE_SIZE,
    TodoPlan, TodoPlanContent, TodoPlanCursor, TodoPlanPage,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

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

    /// Reads an owner's plan only when it was saved for this exact work continuation.
    ///
    /// Project work follows the durable task identity; host chat follows the durable run
    /// identity. Plans saved before provenance existed deliberately do not nudge a new request.
    pub fn continuing_owner_todo_plan(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<Option<TodoPlan>, StoreError> {
        self.with_connection(move |connection| {
            let transaction = connection.unchecked_transaction()?;
            let source = crate::runs::load_run(&transaction, run)?;
            crate::runs::validate_live_run(&transaction, &source, owner)?;
            if source.attempt != attempt {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            crate::seat_view::validate_seat_scope(
                &transaction,
                source.context.project(),
                owner,
            )?;
            let plan = {
                let mut statement = transaction.prepare(
                    "SELECT todo_revision,todo_items_json,project_id,todo_source_task_id,todo_source_run_id
                     FROM seats WHERE id=?1",
                )?;
                let mut rows = statement.query([owner.to_string()])?;
                let row = rows
                    .next()?
                    .ok_or(StoreError::Team(crate::TeamErrorKind::SeatNotFound))?;
                let saved_project: Option<String> = row.get(2)?;
                let source_task: Option<String> = row.get(3)?;
                let source_run: Option<String> = row.get(4)?;
                let continues = match source.context.task() {
                    Some(task) => {
                        let task = task.to_string();
                        source_task.as_deref() == Some(task.as_str())
                    }
                    None => {
                        let continuation_source: Option<String> = transaction
                            .query_row(
                                "SELECT source_run_id FROM wake_intents WHERE delivered_run_id=?1",
                                [run.to_string()],
                                |row| row.get(0),
                            )
                            .optional()?;
                        let run = run.to_string();
                        source_task.is_none()
                            && (source_run.as_deref() == Some(run.as_str())
                                || source_run == continuation_source)
                    }
                };
                if !continues {
                    None
                } else {
                    let project = saved_project.as_deref().map(crate::parse_id).transpose()?;
                    if project != source.context.project() {
                        return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
                    }
                    Some(decode_plan(row, project, owner)?)
                }
            };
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
            let (source_task, source_run) = todo_plan_origin(&transaction, input.run)?;
            transaction.execute(
                "UPDATE seats SET todo_revision=?2,todo_items_json=?3,todo_source_task_id=?4,todo_source_run_id=?5 WHERE id=?1",
                params![
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source
                    ))?,
                    serde_json::to_string(&plan.items)?,
                    source_task,
                    source_run,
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
            let (source_task, source_run) = todo_plan_origin(&transaction, input.run)?;
            transaction.execute(
                "UPDATE seats SET todo_revision=?2,todo_items_json=?3,todo_source_task_id=?4,todo_source_run_id=?5 WHERE id=?1",
                params![
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                        source
                    ))?,
                    serde_json::to_string(&plan.items)?,
                    source_task,
                    source_run,
                ],
            )?;
            transaction.commit()?;
            Ok(plan)
        })
    }
}

fn todo_plan_origin(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<(Option<String>, String), StoreError> {
    let source = crate::runs::load_run(transaction, run)?;
    Ok((
        source.context.task().map(|task| task.to_string()),
        run.to_string(),
    ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{NewRun, RunState, RunTarget, TodoItem, TodoItemId, TodoStatus, WakeId};

    fn host_plan_input(seat: SeatId, run: RunId) -> ReplaceSeatTodoPlanInput {
        ReplaceSeatTodoPlanInput {
            seat,
            run,
            attempt: AttemptId::FIRST,
            owner: seat,
            expected_revision: 0,
            new_item_ids: None,
            content: TodoPlanContent {
                items: vec![TodoItem {
                    id: TodoItemId::new(),
                    title: "Resume the host work".into(),
                    status: TodoStatus::InProgress,
                    blocked_reason: None,
                }],
            },
        }
    }

    #[test]
    fn host_plan_requires_the_delivered_wake_to_name_its_origin_run() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("store.sqlite")).unwrap();
        let owner = store.hull_seat_id();
        let source_run = RunId::new();
        store
            .begin_run(&NewRun {
                id: source_run,
                target: RunTarget::Host,
                seat: owner,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .replace_seat_todo_plan(host_plan_input(owner, source_run))
            .unwrap();
        store
            .finish_run(source_run, RunState::Interrupted, owner, None)
            .unwrap();

        let wake = WakeId::new();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO wake_intents(id,target_seat,source_run_id,state,shell_task_id)
                     VALUES(?1,?2,?3,'pending',?4)",
                    rusqlite::params![
                        wake.to_string(),
                        owner.to_string(),
                        source_run.to_string(),
                        "todo-plan-continuation"
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        let resumed_run = RunId::new();
        store
            .admit_generate(
                &NewRun {
                    id: resumed_run,
                    target: RunTarget::Host,
                    seat: owner,
                    route_id: "route".into(),
                    model: "model".into(),
                },
                crate::GenerateAdmissionOptions {
                    wake: Some((wake, None)),
                    ..crate::GenerateAdmissionOptions::default()
                },
            )
            .unwrap();
        assert!(
            store
                .continuing_owner_todo_plan(resumed_run, AttemptId::FIRST, owner)
                .unwrap()
                .is_some()
        );
        store
            .finish_run(resumed_run, RunState::Completed, owner, None)
            .unwrap();

        let fresh_run = RunId::new();
        store
            .begin_run(&NewRun {
                id: fresh_run,
                target: RunTarget::Host,
                seat: owner,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        assert!(
            store
                .continuing_owner_todo_plan(fresh_run, AttemptId::FIRST, owner)
                .unwrap()
                .is_none()
        );
    }
}
