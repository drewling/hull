use crate::{ProjectId, Store, StoreError, validate_project_exists};
use rusqlite::{TransactionBehavior, params};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkDismissalKind {
    Inbox,
    Delivered,
}

impl WorkDismissalKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Delivered => "delivered",
        }
    }
}

impl Store {
    pub fn set_work_dismissal(
        &self,
        project: ProjectId,
        work_id: &str,
        kind: WorkDismissalKind,
        dismissed: bool,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            if dismissed {
                transaction.execute("INSERT OR IGNORE INTO work_dismissals(project_id,work_id,kind) VALUES (?1,?2,?3)", params![project.to_string(), work_id, kind.as_str()])?;
            } else {
                transaction.execute("DELETE FROM work_dismissals WHERE project_id=?1 AND work_id=?2 AND kind=?3", params![project.to_string(), work_id, kind.as_str()])?;
            }
            Ok(transaction.commit()?)
        })
    }

    pub fn work_dismissal_ids(
        &self,
        project: ProjectId,
        kind: WorkDismissalKind,
    ) -> Result<HashSet<String>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction
                .prepare("SELECT work_id FROM work_dismissals WHERE project_id=?1 AND kind=?2")?;
            let ids = statement
                .query_map(params![project.to_string(), kind.as_str()], |row| {
                    row.get(0)
                })?
                .collect::<Result<HashSet<_>, _>>()?;
            drop(statement);
            transaction.commit()?;
            Ok(ids)
        })
    }
}
