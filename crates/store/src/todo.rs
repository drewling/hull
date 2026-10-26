use hull_core::{
    Actor, AggregateId, CommandId, DomainEvent, OwnerFence, ProjectId, RunId, Scope, SeatId,
    Timestamp, TodoItem, TodoPlan, TodoPlanContent,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{CommitReceipt, Store, StoreError};

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 23 {
        return Ok(());
    }
    if version != 22 {
        return Err(StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE seat_todo_plans(
             project_id TEXT NOT NULL REFERENCES projects(id),
             seat_id TEXT NOT NULL REFERENCES seats(id),
             revision INTEGER NOT NULL CHECK(revision > 0),
             items_json TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             event_cursor INTEGER NOT NULL REFERENCES events(cursor),
             PRIMARY KEY(project_id,seat_id)
         );
         PRAGMA user_version=23;",
    )?;
    transaction.commit()?;
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceSeatTodoPlanInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub actor: Actor,
    pub fence: OwnerFence,
    pub expected_revision: u64,
    pub content: TodoPlanContent,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatTodoPlanCommit {
    pub receipt: CommitReceipt,
    pub plan: TodoPlan,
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
        project: ProjectId,
        seat: SeatId,
    ) -> Result<TodoPlan, StoreError> {
        let authorized = match actor {
            Actor::Seat(actor_seat) => actor_seat == seat,
            Actor::User => authorized_projects.contains(&project),
            Actor::System => false,
        };
        if !authorized {
            return Err(StoreError::TodoNotAuthorized);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            crate::validate_project_seat(&transaction, project, seat)?;
            let plan = load_plan(&transaction, project, seat)?;
            transaction.commit()?;
            Ok(plan)
        })
    }

    /// Atomically replaces one seat's todo plan, typed journal event, and replay receipt.
    ///
    /// The live run fence authorizes the seat. An exact command replay is returned before the
    /// current plan revision is checked.
    ///
    /// # Errors
    ///
    /// Returns an error when the plan is invalid, the fence is stale, the expected revision does
    /// not match, the command conflicts with a prior payload, or persistence fails.
    pub fn replace_seat_todo_plan(
        &self,
        input: ReplaceSeatTodoPlanInput,
    ) -> Result<SeatTodoPlanCommit, StoreError> {
        let hash = crate::payload_hash(
            "replace_seat_todo_plan",
            &(
                input.project,
                input.seat,
                input.run,
                input.actor,
                input.fence,
                input.expected_revision,
                &input.content,
            ),
        )?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                crate::replay_receipt::<CommitReceipt>(&transaction, input.command_id, &hash)?
            {
                let plan = load_plan(&transaction, input.project, input.seat)?;
                return Ok(SeatTodoPlanCommit { receipt, plan });
            }

            if input.actor != Actor::Seat(input.seat)
                || input.fence.seat != input.seat
                || crate::validate_run_owner_fence(&transaction, input.run, input.fence)?
                    != input.project
            {
                return Err(StoreError::TodoNotAuthorized);
            }
            input
                .content
                .validate()
                .map_err(|source| StoreError::caused(StoreError::InvalidTodoPlan, source))?;
            crate::validate_project_seat(&transaction, input.project, input.seat)?;
            let current = load_plan(&transaction, input.project, input.seat)?;
            if current.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let plan = TodoPlan {
                project: input.project,
                seat: input.seat,
                revision,
                items: input.content.items.clone(),
            };
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = crate::append_event(
                &transaction,
                &scope,
                AggregateId::SeatTodoPlan(input.seat),
                revision,
                input.command_id,
                input.actor,
                DomainEvent::SeatTodoPlanReplaced { plan: plan.clone() },
            )?;
            transaction.execute(
                "INSERT INTO seat_todo_plans(project_id,seat_id,revision,items_json,updated_at,event_cursor)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET
                   revision=excluded.revision,
                   items_json=excluded.items_json,
                   updated_at=excluded.updated_at,
                   event_cursor=excluded.event_cursor",
                params![
                    input.project.to_string(),
                    input.seat.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    serde_json::to_string(&plan.items)?,
                    Timestamp::now().as_utc().to_rfc3339(),
                    i64::try_from(cursor.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            crate::save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(SeatTodoPlanCommit { receipt, plan })
        })
    }
}

fn load_plan(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<TodoPlan, StoreError> {
    let row: Option<(i64, String)> = transaction
        .query_row(
            "SELECT revision,items_json FROM seat_todo_plans WHERE project_id=?1 AND seat_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (revision, items) = match row {
        Some((revision, items)) => (
            u64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            serde_json::from_str::<Vec<TodoItem>>(&items)?,
        ),
        None => (0, Vec::new()),
    };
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
    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(plan)
}
