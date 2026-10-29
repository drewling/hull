//! Bounded, scope-filtered discovery of explicit compact recovery identities.

use crate::{ProjectOperationRef, Store, StoreError, validate_project_seat};
use hull_core::{CommandId, ProjectId, SeatId};
use rusqlite::{TransactionBehavior, params};

const PAGE_SIZE: usize = 50;

/// IDs only: private guidance is never exposed by discovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompactCallerRequestPage {
    pub commands: Vec<CommandId>,
    /// Pass this exact ID as `after` to continue. Ordering does not imply retry safety.
    pub next_after: Option<CommandId>,
}

impl Store {
    /// Lists a stable keyset page of saved request identities for one project and seat.
    ///
    /// # Errors
    /// Rejects invalid project/seat scope, operation permits or malformed persisted IDs.
    pub fn compact_caller_request_page(
        &self,
        project: ProjectId,
        seat: SeatId,
        after: Option<CommandId>,
        operation: &ProjectOperationRef,
    ) -> Result<CompactCallerRequestPage, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, project, seat)?;
            let after = after.map(|id| id.to_string()).unwrap_or_default();
            let mut statement = transaction.prepare(
                "SELECT command_id FROM manual_compact_caller_requests
                 WHERE project_id=?1 AND seat_id=?2 AND command_id>?3
                 ORDER BY command_id ASC LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    seat.to_string(),
                    after,
                    (PAGE_SIZE + 1) as i64
                ],
                |row| row.get::<_, String>(0),
            )?;
            let mut commands = Vec::with_capacity(PAGE_SIZE + 1);
            for row in rows {
                commands.push(
                    uuid::Uuid::parse_str(&row?)
                        .map(CommandId::from_uuid)
                        .map_err(|_| StoreError::MalformedRecord)?,
                );
            }
            drop(statement);
            let has_more = commands.len() > PAGE_SIZE;
            commands.truncate(PAGE_SIZE);
            let next_after = has_more.then(|| commands.last().copied()).flatten();
            transaction.commit()?;
            Ok(CompactCallerRequestPage {
                commands,
                next_after,
            })
        })
    }
}
