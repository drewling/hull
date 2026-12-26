use crate::{ProjectId, Store, StoreError, Timestamp, validate_project_exists};
use hull_core::{ClearedResults, DecisionId, WorkDismissalIdentity, WorkDismissalKind};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};
use std::collections::{HashMap, HashSet};

fn kind_text(kind: WorkDismissalKind) -> &'static str {
    match kind {
        WorkDismissalKind::Inbox => "inbox",
        WorkDismissalKind::Delivered => "delivered",
    }
}

fn scope_id(project: Option<ProjectId>) -> String {
    project.map_or_else(|| "host".to_owned(), |project| project.to_string())
}

/// Delivered results through `?2` that are the newest revision of their assignment, in project
/// `?1`, as `(id, revision)`.
fn delivered_through(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    through: Timestamp,
) -> Result<Vec<(String, i64)>, StoreError> {
    let mut statement = transaction.prepare(&format!(
        "WITH {} SELECT id,task_revision FROM deliveries
         WHERE newest_revision=1 AND outcome_declared_at <= ?2",
        crate::project_completed_work::DELIVERIES
    ))?;
    let rows = statement
        .query_map(params![project.to_string(), through.to_string()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

impl Store {
    /// Imports the old preference-backed dismissals in one transaction.
    /// Missing or ended work is intentionally ignored; a failed write rolls back every import.
    pub fn import_legacy_work_dismissals(
        &self,
        set_aside: &HashSet<DecisionId>,
        cleared_results: &HashMap<ProjectId, ClearedResults>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for decision in set_aside {
                let record: Option<(Option<String>, i64)> = transaction
                    .query_row(
                        "SELECT project_id,revision FROM decisions
                         WHERE decision_id=?1 AND state='open' AND urgency='normal'
                           AND json_array_length(json_extract(blocked_json,'$.items'))=0",
                        params![decision.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                if let Some((project, revision)) = record {
                    let scope = project.clone().unwrap_or_else(|| "host".to_owned());
                    transaction.execute(
                        "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                         VALUES (?1,?2,?3,?4,'inbox')",
                        params![scope, project, decision.to_string(), revision],
                    )?;
                }
            }
            for (project, cleared) in cleared_results {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                    params![project.to_string()],
                    |row| row.get(0),
                )?;
                if !exists {
                    continue;
                }
                for task in &cleared.tasks {
                    let record: Option<(String, i64)> = transaction
                        .query_row(
                            "SELECT id,revision FROM tasks
                             WHERE project_id=?1 AND id=?2 AND state='completed' AND outcome_revision IS NOT NULL",
                            params![project.to_string(), task.to_string()],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?;
                    if let Some((work_id, revision)) = record {
                        transaction.execute(
                            "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                             VALUES (?1,?2,?3,?4,'delivered')",
                            params![project.to_string(), project.to_string(), work_id, revision],
                        )?;
                    }
                }
                if let Some(through) = cleared.through {
                    let deliveries = delivered_through(&transaction, *project, through)?;
                    for (work_id, revision) in deliveries {
                        transaction.execute(
                            "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                             VALUES (?1,?2,?3,?4,'delivered')",
                            params![project.to_string(), project.to_string(), work_id, revision],
                        )?;
                    }
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Dismisses the deliveries that were visible when the user chose a Delivered cursor.
    ///
    /// The cursor is resolved to concrete task ids inside the same write transaction. Later
    /// deliveries, including a new revision of an earlier task, are therefore not hidden.
    pub fn dismiss_delivered_through(
        &self,
        project: ProjectId,
        through: Timestamp,
    ) -> Result<HashSet<WorkDismissalIdentity>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            let ids = delivered_through(&transaction, project, through)?;
            for (work_id, revision) in &ids {
                transaction.execute(
                    "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                     VALUES (?1,?2,?3,?4,'delivered')",
                    params![project.to_string(), project.to_string(), work_id, revision],
                )?;
            }
            transaction.commit()?;
            ids.into_iter()
                .map(|(work_id, revision)| {
                    let revision = u64::try_from(revision).map_err(|_| {
                        StoreError::Persistence(crate::PersistenceError::MalformedRecord)
                    })?;
                    Ok(WorkDismissalIdentity { work_id, revision })
                })
                .collect()
        })
    }

    /// Dismisses, or with `dismissed` false restores, exact work revisions in one transaction.
    pub fn set_work_dismissals(
        &self,
        project: Option<ProjectId>,
        dismissals: &HashSet<WorkDismissalIdentity>,
        kind: WorkDismissalKind,
        dismissed: bool,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(project) = project {
                validate_project_exists(&transaction, project)?;
            }
            for dismissal in dismissals {
                let revision = i64::try_from(dismissal.revision)
                    .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
                if dismissed {
                    transaction.execute(
                        "INSERT OR IGNORE INTO work_dismissals(scope_id,project_id,work_id,revision,kind)
                         VALUES (?1,?2,?3,?4,?5)",
                        params![scope_id(project), project.map(|id| id.to_string()), dismissal.work_id, revision, kind_text(kind)],
                    )?;
                } else {
                    transaction.execute(
                        "DELETE FROM work_dismissals WHERE scope_id=?1 AND work_id=?2 AND revision=?3 AND kind=?4",
                        params![scope_id(project), dismissal.work_id, revision, kind_text(kind)],
                    )?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{add_project, open_store};

    #[test]
    fn dismissals_keep_host_and_project_revisions_distinct() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let dismissal = |work_id: &str, revision| {
            HashSet::from([WorkDismissalIdentity {
                work_id: work_id.into(),
                revision,
            }])
        };
        let saved = |project, kind| store.work_dismissals(project, kind).unwrap();
        let set = |project, work: &HashSet<_>, kind, dismissed| {
            store
                .set_work_dismissals(project, work, kind, dismissed)
                .unwrap();
        };
        let scopes = [(None, 1), (Some(project), 2)];
        for (scope, revision) in scopes {
            let decision = dismissal("decision", revision);
            set(scope, &decision, WorkDismissalKind::Inbox, true);
        }
        for (scope, revision) in scopes {
            assert_eq!(
                saved(scope, WorkDismissalKind::Inbox),
                dismissal("decision", revision)
            );
        }

        let delivered = dismissal("delivery", 3);
        for dismissed in [true, false] {
            set(
                Some(project),
                &delivered,
                WorkDismissalKind::Delivered,
                dismissed,
            );
            let expected = if dismissed {
                delivered.clone()
            } else {
                HashSet::new()
            };
            assert_eq!(saved(Some(project), WorkDismissalKind::Delivered), expected);
        }
    }

    #[test]
    fn legacy_import_ignores_work_from_deleted_projects() {
        let (_directory, store) = open_store();
        let cleared = HashMap::from([(
            ProjectId::new(),
            ClearedResults {
                through: Some(Timestamp::now()),
                tasks: vec![],
            },
        )]);
        store
            .import_legacy_work_dismissals(&HashSet::new(), &cleared)
            .unwrap();
    }

    #[test]
    fn legacy_import_keeps_urgent_and_blocked_decisions_visible() {
        let (_directory, store) = open_store();
        let normal = DecisionId::new();
        let urgent = DecisionId::new();
        let blocked = DecisionId::new();
        store
            .with_connection(|connection| {
                for (id, urgency, blocked_json) in [
                    (normal, "normal", r#"{"items":[]}"#),
                    (urgent, "urgent", r#"{"items":[]}"#),
                    (blocked, "normal", r#"{"items":[{}]}"#),
                ] {
                    connection.execute(
                        "INSERT INTO decisions(project_id,decision_id,requester_seat_id,urgency,created_at,state,revision,
                           blocked_json,question_kind,question,response_options_json,evidence_json,review_links_json,ambiguous_triage_json)
                         VALUES(NULL,?1,?2,?3,?4,'open',1,?5,'choose','Question','[]','[]','[]','[]')",
                        params![id.to_string(), hull_core::SeatId::HULL_LEAD.to_string(), urgency, Timestamp::now().to_string(), blocked_json],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        store
            .import_legacy_work_dismissals(
                &HashSet::from([normal, urgent, blocked]),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(
            store
                .work_dismissals(None, WorkDismissalKind::Inbox)
                .unwrap(),
            HashSet::from([WorkDismissalIdentity {
                work_id: normal.to_string(),
                revision: 1,
            }])
        );
    }
}
