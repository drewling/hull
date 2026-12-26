use super::{
    ProjectId, ProjectListEntry, ProjectListEntryPage, SeatId, Store, StoreError, Timestamp,
    parse_id, parse_timestamp, timestamp_text, validate_project_exists,
};
use hull_core::{
    PodRecord, ProjectCreationOutcome, ProjectLeadState, ProjectListItem, ProjectListPage,
    ProjectRecord, ProjectRoster, ProjectSeatCursor, ProjectSeatPage, SeatRecord,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};

pub(crate) mod roster;
mod seat;

pub(super) const MAX_PROJECT_ROSTER_LIMIT: usize = 500;

pub(super) fn project_is_archived_in(
    connection: &rusqlite::Connection,
    project: ProjectId,
) -> Result<bool, StoreError> {
    connection
        .query_row(
            "SELECT archived_at IS NOT NULL FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))
}

impl Store {
    /// Creates a project rooted at a canonical absolute workspace folder.
    ///
    /// Returns whether the project was created or the root already existed.
    ///
    /// # Errors
    ///
    /// Returns an error if the root is not absolute or UTF-8, the name is invalid, or any
    /// database or serialization operation fails.
    pub fn create_project(
        &self,
        project: ProjectId,
        name: &str,
        root: &Path,
    ) -> Result<ProjectCreationOutcome, StoreError> {
        let root_text = root
            .to_str()
            .filter(|_| root.is_absolute())
            .ok_or(StoreError::Project(crate::ProjectErrorKind::InvalidRoot))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing = transaction
                .query_row(
                    "SELECT id FROM projects WHERE root=?1 ORDER BY (archived_at IS NOT NULL),sort_order,id LIMIT 1",
                    [root_text],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                let existing = parse_id(&existing)?;
                transaction.commit()?;
                return Ok(ProjectCreationOutcome::AlreadyExists(existing));
            }
            let name = super::normalize_project_name(name)?;
            let created_at = Timestamp::now();
            let sort_order: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                [],
                |row| row.get(0),
            )?;
            transaction.execute(
                "INSERT INTO projects(id, name, created_at, root, sort_order) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    project.to_string(),
                    name,
                    created_at.to_string(),
                    root_text,
                    sort_order
                ],
            )?;
            transaction.commit()?;
            Ok(ProjectCreationOutcome::Created(project))
        })
    }

    /// Reads the stored root for one project.
    ///
    /// # Errors
    /// Returns an error if the project does not exist or the Store cannot be read.
    pub fn project_root(&self, project: ProjectId) -> Result<PathBuf, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    "SELECT root FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(PathBuf::from)
                .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))
        })
    }

    /// Reads whether a single project is archived.
    ///
    /// # Errors
    /// Returns an error if the project does not exist or cannot be read.
    pub fn project_is_archived(&self, project: ProjectId) -> Result<bool, StoreError> {
        self.with_connection(|connection| project_is_archived_in(connection, project))
    }

    /// Puts the project the user just messaged at the top of the list; `true` when it moved.
    /// `sort_order` descends, so a new project, which takes the next value, starts there too.
    ///
    /// # Errors
    /// Returns a storage error.
    pub fn move_project_to_top(&self, project: ProjectId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let moved = connection.execute(
                "UPDATE projects
                    SET sort_order=(SELECT MAX(sort_order)+1 FROM projects)
                  WHERE id=?1 AND sort_order<=(SELECT MAX(sort_order) FROM projects
                      WHERE archived_at IS NULL AND id<>?1)",
                [project.to_string()],
            )?;
            Ok(moved > 0)
        })
    }

    /// Reads a bounded project list, active first, the one the user messaged most recently on top.
    ///
    /// # Errors
    ///
    /// Returns an error if the limit or offset is invalid, or if reading the database fails.
    pub fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        self.list_projects_inner(offset, limit)
    }

    /// Reads a bounded project page with each active project's validated lead label.
    ///
    /// Archived projects remain in the page order, but their lead details are omitted because
    /// Runtime does not show them in the Hull lead's project list.
    ///
    /// # Errors
    /// Returns an error for invalid bounds, malformed lead designation, or a failed query.
    pub fn list_project_entries(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListEntryPage, StoreError> {
        self.list_project_entries_inner(None, offset, limit)
    }

    /// Reads a live run owner's project page and lead labels in one Store connection operation.
    ///
    /// # Errors
    /// Returns an error for an invalid run owner, invalid bounds, malformed lead designation, or a
    /// failed query.
    pub fn list_project_entries_for_run_owner(
        &self,
        run: hull_core::RunId,
        owner: SeatId,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListEntryPage, StoreError> {
        self.list_project_entries_inner(Some((run, owner)), offset, limit)
    }

    fn list_project_entries_inner(
        &self,
        authority: Option<(hull_core::RunId, SeatId)>,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListEntryPage, StoreError> {
        let (query_limit, query_offset, next_offset) = Self::project_list_bounds(offset, limit)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            if let Some((run, owner)) = authority {
                super::runs::validate_live_run_owner(&transaction, run, owner)?;
            }
            let page = Self::read_project_list_entry_page(
                &transaction,
                query_limit,
                query_offset,
                next_offset,
                limit,
            )?;
            transaction.commit()?;
            Ok(page)
        })
    }

    fn list_projects_inner(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        let (query_limit, query_offset, next_offset) = Self::project_list_bounds(offset, limit)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let page = Self::read_project_list_page(
                &transaction,
                query_limit,
                query_offset,
                next_offset,
                limit,
            )?;
            transaction.commit()?;
            Ok(page)
        })
    }

    fn project_list_bounds(offset: usize, limit: usize) -> Result<(i64, i64, usize), StoreError> {
        if limit == 0 || limit > super::MAX_PROJECT_LIST_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        let query_limit = i64::try_from(limit + 1).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        let query_offset = i64::try_from(offset).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        let next_offset = offset
            .checked_add(limit)
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        Ok((query_limit, query_offset, next_offset))
    }

    fn read_project_list_entry_page(
        transaction: &rusqlite::Transaction<'_>,
        query_limit: i64,
        query_offset: i64,
        next_offset: usize,
        limit: usize,
    ) -> Result<ProjectListEntryPage, StoreError> {
        let mut statement = transaction.prepare(
            "SELECT p.id,p.name,p.root,p.created_at,p.sort_order,p.archived_at,
                    p.lead_state,p.lead_seat_id,s.project_id,s.name,
                    EXISTS(SELECT 1 FROM runs WHERE project_id=p.id AND state='running')
               FROM projects p
               LEFT JOIN seats s ON s.id=p.lead_seat_id
              ORDER BY (p.archived_at IS NOT NULL),p.sort_order DESC,p.id
              LIMIT ?1 OFFSET ?2",
        )?;
        let mut rows = statement.query(params![query_limit, query_offset])?;
        let mut entries = Vec::with_capacity(limit);
        let mut has_more = false;
        let mut added = crate::project_folders::added_folders_by_project(transaction)?;
        while let Some(row) = rows.next()? {
            if entries.len() == limit {
                has_more = true;
                break;
            }
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let root = PathBuf::from(row.get::<_, String>(2)?);
            let created_at = parse_timestamp(&row.get::<_, String>(3)?)?;
            let order = u64::try_from(row.get::<_, i64>(4)?).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            let archived_at = row
                .get::<_, Option<String>>(5)?
                .as_deref()
                .map(parse_timestamp)
                .transpose()?;
            let project = ProjectListItem {
                id,
                running: row.get(10)?,
                name: row.get(1)?,
                root,
                created_at,
                order,
                archived_at,
                added_folders: added.remove(&id.to_string()).unwrap_or_default(),
            };
            let (lead_seat, lead_seat_name) = if project.archived_at.is_some() {
                (None, None)
            } else {
                let seat_project = row.get::<_, Option<String>>(8)?;
                project_list_lead(
                    project.id,
                    &row.get::<_, String>(6)?,
                    row.get(7)?,
                    seat_project.as_deref(),
                    row.get(9)?,
                )?
            };
            entries.push(ProjectListEntry {
                project,
                lead_seat,
                lead_seat_name,
            });
        }
        Ok(ProjectListEntryPage {
            entries,
            next_offset: has_more.then_some(next_offset),
        })
    }

    fn read_project_list_page(
        transaction: &rusqlite::Transaction<'_>,
        query_limit: i64,
        query_offset: i64,
        next_offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        let mut statement = transaction.prepare(
            "SELECT id,name,root,created_at,sort_order,archived_at,
                  EXISTS(SELECT 1 FROM runs WHERE project_id=projects.id AND state='running')
           FROM projects
          ORDER BY (archived_at IS NOT NULL),sort_order DESC,id
          LIMIT ?1 OFFSET ?2",
        )?;
        let mut rows = statement.query(params![query_limit, query_offset])?;
        let mut projects = Vec::with_capacity(limit);
        let mut has_more = false;
        let mut added = crate::project_folders::added_folders_by_project(transaction)?;
        while let Some(row) = rows.next()? {
            if projects.len() == limit {
                has_more = true;
                break;
            }
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let root = PathBuf::from(row.get::<_, String>(2)?);
            let created_at = parse_timestamp(&row.get::<_, String>(3)?)?;
            let order = u64::try_from(row.get::<_, i64>(4)?).map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            let archived_at = row
                .get::<_, Option<String>>(5)?
                .as_deref()
                .map(parse_timestamp)
                .transpose()?;
            projects.push(ProjectListItem {
                running: row.get(6)?,
                id,
                name: row.get(1)?,
                root,
                created_at,
                order,
                archived_at,
                added_folders: added.remove(&id.to_string()).unwrap_or_default(),
            });
        }
        Ok(ProjectListPage {
            projects,
            next_offset: has_more.then_some(next_offset),
        })
    }

    /// Renames a project atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the name is invalid, or persistence fails.
    pub fn rename_project(&self, project: ProjectId, name: &str) -> Result<(), StoreError> {
        let name = super::normalize_project_name(name)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            transaction.execute(
                "UPDATE projects SET name=?2 WHERE id=?1",
                params![project.to_string(), name],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Points a project at a new canonical root, keeping its identity and history.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the root is not an absolute UTF-8 path,
    /// another project already uses it, or persistence fails.
    pub fn set_project_root(&self, project: ProjectId, root: &Path) -> Result<(), StoreError> {
        let root_text = root
            .to_str()
            .filter(|_| root.is_absolute())
            .ok_or(StoreError::Project(crate::ProjectErrorKind::InvalidRoot))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::project_folders::check_root_name(&transaction, project, root)?;
            let taken = transaction
                .query_row(
                    "SELECT 1 FROM projects WHERE root=?2 AND id<>?1",
                    params![project.to_string(), root_text],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if taken {
                return Err(StoreError::Project(crate::ProjectErrorKind::RootInUse));
            }
            transaction.execute(
                "UPDATE projects SET root=?2 WHERE id=?1",
                params![project.to_string(), root_text],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Archives or restores a project. Restoring appends it to the active list.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist or persistence fails.
    pub fn set_project_archived(
        &self,
        project: ProjectId,
        archived: bool,
    ) -> Result<(), StoreError> {
        self.change_project_archived(project, archived, None)
            .map(|_| ())
    }

    /// Changes archive state only if the last observed archive timestamp still matches.
    /// An active project has no timestamp, so an intervening archive and restore is not detected.
    ///
    /// # Errors
    /// Returns an error if the project does not exist or persistence fails.
    pub fn set_project_archived_if(
        &self,
        project: ProjectId,
        expected_archived_at: Option<Timestamp>,
        archived: bool,
    ) -> Result<bool, StoreError> {
        self.change_project_archived(project, archived, Some(expected_archived_at))
    }

    /// Permanently removes a project and everything stored for it: seats, tasks, runs,
    /// transcripts, decisions, routines and activity. Nothing outside the Store is touched.
    ///
    /// # Errors
    /// Returns an error if the project does not exist or persistence fails.
    pub fn delete_project(&self, project: ProjectId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            self.withdraw_about_project(&transaction, project)?;
            // Projects and their seats reference each other; check at commit instead of per row.
            transaction.execute_batch("PRAGMA defer_foreign_keys=ON")?;
            let seats = "SELECT id FROM seats WHERE project_id=?1";
            let tasks = "SELECT id FROM tasks WHERE project_id=?1";
            let runs = "SELECT id FROM runs WHERE project_id=?1 OR seat_id IN (SELECT id FROM seats WHERE project_id=?1)";
            let decisions = "SELECT decision_id FROM decisions WHERE project_id=?1 OR requester_seat_id IN (SELECT id FROM seats WHERE project_id=?1) OR source_run_id IN (SELECT id FROM runs WHERE project_id=?1 OR seat_id IN (SELECT id FROM seats WHERE project_id=?1))";
            for statement in [
                format!("DELETE FROM wake_intents WHERE project_id=?1 OR task_id IN ({tasks}) OR target_seat IN ({seats}) OR source_run_id IN ({runs}) OR decision_id IN ({decisions})"),
                format!("DELETE FROM decisions WHERE decision_id IN ({decisions})"),
                format!("DELETE FROM activity WHERE project_id=?1 OR seat_id IN ({seats})"),
                format!("DELETE FROM usage WHERE project_id=?1 OR run_id IN ({runs})"),
                format!("DELETE FROM run_final_replies WHERE run_id IN ({runs})"),
                format!("DELETE FROM transcripts WHERE run_id IN ({runs})"),
                format!("DELETE FROM task_outcome_evidence WHERE task_id IN ({tasks})"),
                format!("DELETE FROM pending_messages WHERE seat_id IN ({seats}) OR task_id IN ({tasks})"),
                format!("DELETE FROM runs WHERE id IN ({runs})"),
                "DELETE FROM tasks WHERE project_id=?1".to_owned(),
                "DELETE FROM slices WHERE project_id=?1".to_owned(),
                "DELETE FROM missions WHERE project_id=?1".to_owned(),
                "DELETE FROM routine_occurrences WHERE project_id=?1".to_owned(),
                "DELETE FROM routines WHERE project_id=?1".to_owned(),
                "DELETE FROM portable_definition_sources WHERE project_id=?1".to_owned(),
                "DELETE FROM seats WHERE project_id=?1".to_owned(),
                "DELETE FROM pods WHERE project_id=?1".to_owned(),
                "DELETE FROM project_folders WHERE project_id=?1".to_owned(),
                "DELETE FROM projects WHERE id=?1".to_owned(),
            ] {
                transaction.execute(&statement, [project.to_string()])?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    fn change_project_archived(
        &self,
        project: ProjectId,
        archived: bool,
        expected: Option<Option<Timestamp>>,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current: Option<Option<String>> = transaction
                .query_row(
                    "SELECT archived_at FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            };
            if expected.is_some_and(|expected| current != expected.map(timestamp_text)) {
                return Ok(false);
            }
            if current.is_some() == archived {
                transaction.commit()?;
                return Ok(true);
            }
            let archived_at = archived.then(Timestamp::now);
            let order = if archived {
                None
            } else {
                Some(transaction.query_row(
                    "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            };
            transaction.execute(
                "UPDATE projects SET archived_at=?2,sort_order=COALESCE(?3,sort_order) WHERE id=?1",
                params![project.to_string(), archived_at.map(timestamp_text), order],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }
}

fn project_list_lead(
    project: ProjectId,
    state_text: &str,
    seat_text: Option<String>,
    seat_project: Option<&str>,
    seat_name: Option<String>,
) -> Result<(Option<SeatId>, Option<String>), StoreError> {
    const INVALID_DESIGNATION: StoreError = StoreError::Team(crate::TeamErrorKind::ProjectLead(
        crate::ProjectLeadErrorKind::InvalidDesignation,
    ));
    let state = match state_text {
        "uninitialized" => ProjectLeadState::Uninitialized,
        "designated" => ProjectLeadState::Designated,
        _ => {
            return Err(INVALID_DESIGNATION);
        }
    };
    match (state, seat_text) {
        (ProjectLeadState::Uninitialized, None) => Ok((None, None)),
        (ProjectLeadState::Designated, Some(seat_text)) => {
            let seat = parse_id(&seat_text).map_err(|_| INVALID_DESIGNATION)?;
            if seat_project != Some(project.to_string().as_str()) {
                return Err(INVALID_DESIGNATION);
            }
            Ok((Some(seat), Some(seat_name.ok_or(INVALID_DESIGNATION)?)))
        }
        _ => Err(INVALID_DESIGNATION),
    }
}
