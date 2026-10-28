use super::{EventCursor, ProjectId, Store, StoreError, parse_id};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum number of journal rows scanned by one project-list change read.
pub const MAX_PROJECT_LIST_CHANGE_PAGE_SIZE: usize = 1_000;

/// Project-list changes found while advancing through the shared event journal.
///
/// `next_cursor` includes scanned events unrelated to the project list. This lets consumers
/// advance in bounded steps without repeatedly reading the same global-journal rows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListChangePage {
    pub changed_projects: Vec<ProjectId>,
    pub next_cursor: EventCursor,
}

impl Store {
    /// Scans a bounded range of the shared journal for project-list mutations.
    ///
    /// Other project and owner-global event payloads are not returned. The cursor advances over
    /// all scanned journal rows so a long-lived consumer does not repeatedly scan unrelated work.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid cursor/page bound, malformed journal data, or a database
    /// failure.
    pub fn project_list_changes_after(
        &self,
        cursor: EventCursor,
        limit: usize,
    ) -> Result<ProjectListChangePage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_LIST_CHANGE_PAGE_SIZE {
            return Err(StoreError::LimitExceeded);
        }
        let cursor_value = i64::try_from(cursor.get())
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let limit_value = i64::try_from(limit)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let mut statement = transaction.prepare(
                "SELECT cursor,project_id,json_extract(payload,'$.event.kind')
                   FROM events
                  WHERE cursor>?1
                  ORDER BY cursor
                  LIMIT ?2",
            )?;
            let rows = statement.query_map(params![cursor_value, limit_value], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            let mut changed_projects = Vec::new();
            let mut seen_projects = HashSet::new();
            let mut next_cursor = cursor;
            for row in rows {
                let (raw_cursor, project_text, event_kind) = row?;
                next_cursor =
                    EventCursor::new(u64::try_from(raw_cursor).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?);
                if matches!(
                    event_kind.as_deref(),
                    Some(
                        "project_created"
                            | "project_renamed"
                            | "project_archived"
                            | "project_reordered"
                    )
                ) {
                    let project_text = project_text.ok_or(StoreError::MalformedRecord)?;
                    let project = parse_id(&project_text)?;
                    if seen_projects.insert(project) {
                        changed_projects.push(project);
                    }
                }
            }
            drop(statement);
            transaction.commit()?;
            Ok(ProjectListChangePage {
                changed_projects,
                next_cursor,
            })
        })
    }
}
