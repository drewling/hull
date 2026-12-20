use crate::{ProjectId, Store, StoreError, Timestamp, validate_project_exists};
use hull_core::{WorkDismissalIdentity, WorkDismissalKind};
use rusqlite::{TransactionBehavior, params};
use std::collections::HashSet;

fn kind_text(kind: WorkDismissalKind) -> &'static str {
    match kind {
        WorkDismissalKind::Inbox => "inbox",
        WorkDismissalKind::Delivered => "delivered",
    }
}

fn scope_id(project: Option<ProjectId>) -> String {
    project.map_or_else(|| "host".to_owned(), |project| project.to_string())
}

impl Store {
    /// Dismisses the deliveries that were visible when the user chose a Delivered cursor.
    ///
    /// The cursor is resolved to concrete task ids inside the same write transaction. Later
    /// deliveries, including a new revision of an earlier task, are therefore not hidden.
    pub fn dismiss_delivered_through(
        &self,
        project: ProjectId,
        through: Timestamp,
    ) -> Result<HashSet<String>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "WITH deliveries AS (
                     SELECT t.id, t.revision, t.outcome_declared_at,
                            ROW_NUMBER() OVER (PARTITION BY COALESCE(t.revision_root,t.id)
                                ORDER BY t.rowid DESC,t.outcome_declared_at DESC,t.id DESC) AS newest_revision
                     FROM (SELECT *, rowid, reply_message_id IS NOT NULL
                                  AND reply_message_id IS json_extract(input_json,'$[0].id') AS reply
                           FROM tasks
                           WHERE project_id=?1 AND state='completed' AND outcome_revision IS NOT NULL) t
                     WHERE t.accepted_at IS NOT NULL OR (t.delivery_requested=1 AND NOT t.reply)
                 )
                 SELECT id, revision FROM deliveries
                 WHERE newest_revision=1 AND outcome_declared_at <= ?2",
            )?;
            let ids = statement
                .query_map(params![project.to_string(), through.to_string()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            for (work_id, revision) in &ids {
                transaction.execute(
                    "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                     VALUES (?1,?2,?3,?4,'delivered')",
                    params![project.to_string(), project.to_string(), work_id, revision],
                )?;
            }
            transaction.commit()?;
            Ok(ids.into_iter().map(|(work_id, _)| work_id).collect())
        })
    }

    pub fn set_work_dismissals(
        &self,
        project: Option<ProjectId>,
        work_ids: &[String],
        revision: u64,
        kind: WorkDismissalKind,
        dismissed: bool,
    ) -> Result<(), StoreError> {
        let revision = i64::try_from(revision)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(project) = project {
                validate_project_exists(&transaction, project)?;
            }
            for work_id in work_ids {
                if dismissed {
                    transaction.execute(
                        "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                         VALUES (?1,?2,?3,?4,?5)",
                        params![scope_id(project), project.map(|id| id.to_string()), work_id, revision, kind_text(kind)],
                    )?;
                } else {
                    transaction.execute(
                        "DELETE FROM work_dismissals WHERE scope_id=?1 AND work_id=?2 AND revision=?3 AND kind=?4",
                        params![scope_id(project), work_id, revision, kind_text(kind)],
                    )?;
                }
            }
            Ok(transaction.commit()?)
        })
    }

    pub fn set_work_dismissal(
        &self,
        project: Option<ProjectId>,
        work_id: &str,
        revision: u64,
        kind: WorkDismissalKind,
        dismissed: bool,
    ) -> Result<(), StoreError> {
        self.set_work_dismissals(project, &[work_id.to_owned()], revision, kind, dismissed)
    }

    pub fn work_dismissals(
        &self,
        project: Option<ProjectId>,
        kind: WorkDismissalKind,
    ) -> Result<HashSet<WorkDismissalIdentity>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            if let Some(project) = project {
                validate_project_exists(&transaction, project)?;
            }
            let mut statement = transaction.prepare(
                "SELECT work_id,revision FROM work_dismissals WHERE scope_id=?1 AND kind=?2",
            )?;
            let ids = statement
                .query_map(params![scope_id(project), kind_text(kind)], |row| {
                    let revision = row.get::<_, i64>(1)?;
                    let revision = u64::try_from(revision).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Integer,
                            Box::new(error),
                        )
                    })?;
                    Ok(WorkDismissalIdentity {
                        work_id: row.get(0)?,
                        revision,
                    })
                })?
                .collect::<Result<HashSet<_>, _>>()?;
            drop(statement);
            transaction.commit()?;
            Ok(ids)
        })
    }
}
