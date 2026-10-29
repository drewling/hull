use super::{
    Actor, EventCursor, ProjectId, Store, StoreError, TaskId, Timestamp, current_cursor, parse_id,
    parse_timestamp, validate_project_exists,
};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Maximum number of accepted work items returned for Project Home Recently done.
pub const MAX_PROJECT_RECENTLY_DONE_ITEMS: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRecentlyDoneOutcomeKind {
    Accepted,
}

/// Explicit agent-authored completion linked to the exact revision the user accepted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecentlyDoneCompletion {
    pub revision: u64,
    pub result: String,
    pub actor: Actor,
    pub declared_at: Timestamp,
    /// Whether this completion revision is the one immediately preceding the accepted revision.
    pub current: bool,
}

/// A work item whose authored outcome was accepted by the project user.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecentlyDoneItem {
    pub task: TaskId,
    pub title: String,
    pub outcome_kind: ProjectRecentlyDoneOutcomeKind,
    /// The authored outcome description for the accepted work revision, not generated result text.
    pub accepted_outcome: String,
    pub accepted_revision: u64,
    /// Time the user accepted the completed work. This is not the final queue-close timestamp.
    pub accepted_at: Timestamp,
    /// Generated completion record explicitly linked to this acceptance, if one exists.
    /// Legacy acceptances without a linked declaration have no completion record.
    pub completion: Option<ProjectRecentlyDoneCompletion>,
}

/// Bounded, project-scoped accepted-work page and durable cursor from one Store read transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecentlyDonePage {
    pub project: ProjectId,
    pub items: Vec<ProjectRecentlyDoneItem>,
    /// More currently accepted work items exist beyond this bounded page.
    pub has_more: bool,
    pub work_cursor: EventCursor,
}

impl Store {
    /// Reads up to five currently accepted work items for Project Home Recently done.
    ///
    /// This intentionally exposes only the accepted-work subset. Queue closure alone is not task
    /// acceptance, and the authored outcome is not generated result text. If a completion record
    /// was explicitly linked to the accepted revision, it is returned separately; legacy
    /// acceptances without that link have no completion record. `accepted_at` is the durable
    /// user-acceptance time. The page and `work_cursor` share one SQLite read transaction.
    ///
    /// # Errors
    /// Returns an error if the project is missing, the database cannot be read, or persisted
    /// identifiers/timestamps are malformed.
    pub fn project_recently_done(
        &self,
        project: ProjectId,
    ) -> Result<ProjectRecentlyDonePage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let work_cursor = current_cursor(&transaction)?;
            let query_limit = i64::try_from(MAX_PROJECT_RECENTLY_DONE_ITEMS + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let rows = {
                let mut statement = transaction.prepare(
                    "SELECT t.id,t.title,w.outcome,a.revision,a.accepted_at,a.outcome_revision,
                            o.revision,o.result,o.actor_json,o.declared_at
                     FROM tasks t
                     JOIN work_intents w ON w.task_id=t.id AND w.project_id=t.project_id
                     JOIN work_acceptances a ON a.task_id=w.task_id AND a.revision=w.revision
                     LEFT JOIN work_outcomes o
                       ON o.task_id=a.task_id AND o.revision=a.outcome_revision
                     WHERE t.project_id=?1
                       AND EXISTS(
                         SELECT 1 FROM queue_items q
                         WHERE q.task_id=t.id AND q.state='completed'
                       )
                       AND NOT EXISTS(
                         SELECT 1 FROM queue_items q
                         WHERE q.task_id=t.id AND q.state='pending'
                       )
                       AND (
                         SELECT q.state FROM queue_items q
                         WHERE q.task_id=t.id ORDER BY q.rowid DESC LIMIT 1
                       )='completed'
                     ORDER BY a.accepted_at DESC,t.id ASC
                     LIMIT ?2",
                )?;
                statement
                    .query_map(params![project.to_string(), query_limit], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, Option<i64>>(5)?,
                            row.get::<_, Option<i64>>(6)?,
                            row.get::<_, Option<String>>(7)?,
                            row.get::<_, Option<String>>(8)?,
                            row.get::<_, Option<String>>(9)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let has_more = rows.len() > MAX_PROJECT_RECENTLY_DONE_ITEMS;
            let mut items = Vec::with_capacity(rows.len().min(MAX_PROJECT_RECENTLY_DONE_ITEMS));
            for (
                task_text,
                title,
                accepted_outcome,
                revision,
                accepted_at,
                linked_outcome_revision,
                completion_revision,
                completion_result,
                completion_actor,
                completion_declared_at,
            ) in rows.into_iter().take(MAX_PROJECT_RECENTLY_DONE_ITEMS)
            {
                let completion = match (
                    linked_outcome_revision,
                    completion_revision,
                    completion_result,
                    completion_actor,
                    completion_declared_at,
                ) {
                    (None, None, None, None, None) => None,
                    (
                        Some(linked_revision),
                        Some(completion_revision),
                        Some(result),
                        Some(actor),
                        Some(declared_at),
                    ) if linked_revision == completion_revision => {
                        let completion_revision =
                            u64::try_from(completion_revision).map_err(|source| {
                                StoreError::caused(StoreError::MalformedRecord, source)
                            })?;
                        let accepted_revision = u64::try_from(revision).map_err(|source| {
                            StoreError::caused(StoreError::MalformedRecord, source)
                        })?;
                        Some(ProjectRecentlyDoneCompletion {
                            revision: completion_revision,
                            result,
                            actor: serde_json::from_str(&actor)?,
                            declared_at: parse_timestamp(&declared_at)?,
                            current: completion_revision.checked_add(1) == Some(accepted_revision),
                        })
                    }
                    _ => return Err(StoreError::MalformedRecord),
                };
                items.push(ProjectRecentlyDoneItem {
                    task: parse_id(&task_text)?,
                    title,
                    outcome_kind: ProjectRecentlyDoneOutcomeKind::Accepted,
                    accepted_outcome,
                    accepted_revision: u64::try_from(revision).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                    accepted_at: parse_timestamp(&accepted_at)?,
                    completion,
                });
            }
            transaction.commit()?;
            Ok(ProjectRecentlyDonePage {
                project,
                items,
                has_more,
                work_cursor,
            })
        })
    }
}
