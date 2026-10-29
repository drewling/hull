use super::{EventCursor, ProjectId, Store, StoreError, current_cursor, parse_id};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum number of journal rows scanned by one project-list change read.
pub const MAX_PROJECT_LIST_CHANGE_PAGE_SIZE: usize = 1_000;

/// Project-list and Inbox invalidations found while advancing through the shared event journal.
///
/// `high_water` is fixed for a catch-up sequence. When `has_more` is true, continue with
/// [`Store::project_list_changes_through`] and the same high-water value. Once caught up,
/// `next_cursor` advances through that high-water even when the scanned events did not affect
/// these projections.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListChangePage {
    pub changed_projects: Vec<ProjectId>,
    pub changed_decision_projects: Vec<ProjectId>,
    pub changed_seat_name_projects: Vec<ProjectId>,
    pub next_cursor: EventCursor,
    pub high_water: EventCursor,
    pub has_more: bool,
}

impl Store {
    /// Scans a bounded range of the shared journal for project-list and Inbox invalidations.
    ///
    /// Events outside those projections are not returned. The cursor advances over every scanned
    /// journal row so consumers do not repeatedly scan unrelated work.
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
        self.project_list_changes(cursor, None, limit)
    }

    /// Continues a bounded journal scan through a previously captured high-water cursor.
    ///
    /// Keep `high_water` unchanged across pages until `has_more` is false. This gives a finite
    /// catch-up target even while other writers continue appending journal entries.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid bounds/cursors, malformed journal data, or a database failure.
    pub fn project_list_changes_through(
        &self,
        cursor: EventCursor,
        high_water: EventCursor,
        limit: usize,
    ) -> Result<ProjectListChangePage, StoreError> {
        self.project_list_changes(cursor, Some(high_water), limit)
    }

    fn project_list_changes(
        &self,
        cursor: EventCursor,
        requested_high_water: Option<EventCursor>,
        limit: usize,
    ) -> Result<ProjectListChangePage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_LIST_CHANGE_PAGE_SIZE {
            return Err(StoreError::LimitExceeded);
        }
        let cursor_value = i64::try_from(cursor.get())
            .map_err(|source| StoreError::caused(StoreError::InvalidProjectListCursor, source))?;
        let scan_limit = limit.checked_add(1).ok_or(StoreError::LimitExceeded)?;
        let limit_value = i64::try_from(scan_limit)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let current = current_cursor(&transaction)?;
            let high_water = requested_high_water.unwrap_or(current);
            validate_cursor(&transaction, cursor, current)?;
            validate_cursor(&transaction, high_water, current)?;
            if cursor > high_water {
                return Err(StoreError::InvalidProjectListCursor);
            }
            let high_water_value = i64::try_from(high_water.get()).map_err(|source| {
                StoreError::caused(StoreError::InvalidProjectListCursor, source)
            })?;
            let mut statement = transaction.prepare(
                "SELECT cursor,project_id,json_extract(payload,'$.event.kind')
                   FROM events
                  WHERE cursor>?1 AND cursor<=?2
                  ORDER BY cursor
                  LIMIT ?3",
            )?;
            let rows = statement
                .query_map(
                    params![cursor_value, high_water_value, limit_value],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )?
                .collect::<Result<Vec<_>, _>>()?;
            let page = classify_rows(rows, cursor, high_water, limit)?;
            drop(statement);
            transaction.commit()?;
            Ok(page)
        })
    }
}

type JournalChangeRow = (i64, Option<String>, Option<String>);

fn classify_rows(
    rows: Vec<JournalChangeRow>,
    cursor: EventCursor,
    high_water: EventCursor,
    limit: usize,
) -> Result<ProjectListChangePage, StoreError> {
    let mut changed_projects = Vec::new();
    let mut seen_projects = HashSet::new();
    let mut changed_decision_projects = Vec::new();
    let mut seen_decision_projects = HashSet::new();
    let mut changed_seat_name_projects = Vec::new();
    let mut seen_seat_name_projects = HashSet::new();
    let mut next_cursor = cursor;
    let mut has_more = false;
    for (index, (raw_cursor, project_text, event_kind)) in rows.into_iter().enumerate() {
        if index == limit {
            has_more = true;
            break;
        }
        next_cursor = EventCursor::new(
            u64::try_from(raw_cursor)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        );
        let Some(event_kind) = event_kind.as_deref() else {
            continue;
        };
        if matches!(
            event_kind,
            "project_created" | "project_renamed" | "project_archived" | "project_reordered"
        ) {
            record_project(
                &mut changed_projects,
                &mut seen_projects,
                project_text.as_deref(),
            )?;
        }
        if matches!(
            event_kind,
            "decision_created"
                | "decision_route_advanced"
                | "decision_answered"
                | "decision_cancelled"
                | "decision_model_proposal_recorded"
                | "decision_model_proposal_rejected"
                | "decision_model_proposal_expired"
        ) {
            record_project(
                &mut changed_decision_projects,
                &mut seen_decision_projects,
                project_text.as_deref(),
            )?;
        }
        if event_kind == "seat_created" {
            record_project(
                &mut changed_seat_name_projects,
                &mut seen_seat_name_projects,
                project_text.as_deref(),
            )?;
        }
    }
    if !has_more {
        next_cursor = high_water;
    }
    Ok(ProjectListChangePage {
        changed_projects,
        changed_decision_projects,
        changed_seat_name_projects,
        next_cursor,
        high_water,
        has_more,
    })
}

fn record_project(
    projects: &mut Vec<ProjectId>,
    seen: &mut HashSet<ProjectId>,
    project_text: Option<&str>,
) -> Result<(), StoreError> {
    let project = parse_id(project_text.ok_or(StoreError::MalformedRecord)?)?;
    if seen.insert(project) {
        projects.push(project);
    }
    Ok(())
}

fn validate_cursor(
    transaction: &rusqlite::Transaction<'_>,
    cursor: EventCursor,
    current: EventCursor,
) -> Result<(), StoreError> {
    if cursor > current {
        return Err(StoreError::InvalidProjectListCursor);
    }
    if cursor == EventCursor::ZERO {
        return Ok(());
    }
    let cursor_value = i64::try_from(cursor.get())
        .map_err(|source| StoreError::caused(StoreError::InvalidProjectListCursor, source))?;
    let exists = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE cursor=?1)",
        [cursor_value],
        |row| row.get::<_, bool>(0),
    )?;
    if !exists {
        return Err(StoreError::InvalidProjectListCursor);
    }
    Ok(())
}
