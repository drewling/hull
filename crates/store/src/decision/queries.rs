use super::{
    DecisionHistoryPage, DecisionInboxFilter, DecisionInboxPage, DecisionReadScope, DecisionRecord,
    canonical_projects, load_decision_record, read_decision_snapshot, validate_page_limit,
    validate_read_context,
};
use crate::{Store, StoreError};
use hull_core::{DecisionActivity, DecisionActivityKind, DecisionId, ProjectId};
use rusqlite::{OptionalExtension, Transaction, params};

type InboxCursorKey = (i64, String, String);

fn inbox_state(filter: DecisionInboxFilter) -> &'static str {
    match filter {
        DecisionInboxFilter::WaitingOnYou => "open",
        DecisionInboxFilter::Answered => "answered",
    }
}

fn inbox_page(
    mut rows: Vec<(hull_core::DecisionSnapshot, bool)>,
    limit: usize,
) -> DecisionInboxPage {
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let mut set_aside = Vec::new();
    let decisions: Vec<_> = rows
        .into_iter()
        .map(|(snapshot, aside)| {
            if aside {
                set_aside.push(snapshot.request.id);
            }
            snapshot
        })
        .collect();
    let next_after_id = decisions
        .last()
        .filter(|_| has_more)
        .map(|snapshot| snapshot.request.id);
    DecisionInboxPage {
        decisions,
        set_aside,
        next_after_id,
    }
}

fn load_inbox_candidates(
    transaction: &Transaction<'_>,
    authorization: (&str, bool),
    state: &str,
    after: Option<&InboxCursorKey>,
    limit: usize,
) -> Result<DecisionInboxPage, StoreError> {
    let (project_ids, include_host) = authorization;
    let query_limit = i64::try_from(limit.saturating_add(1)).map_err(|source| {
        StoreError::caused(
            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
            source,
        )
    })?;
    let mut statement = transaction.prepare(
        "SELECT d.*, EXISTS (SELECT 1 FROM work_dismissals w
                 WHERE w.scope_id=COALESCE(d.project_id,'host') AND w.work_id=d.decision_id
                   AND w.revision=d.revision AND w.kind='inbox') AS set_aside
         FROM decisions d
         WHERE (d.project_id IN (SELECT value FROM json_each(?1)) OR (?7=1 AND d.project_id IS NULL)) AND d.state=?2
           AND (?3 IS NULL OR (CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id)>(?3,?4,?5))
         ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id LIMIT ?6",
    )?;
    let mut rows = statement.query(params![
        project_ids,
        state,
        after.map(|key| key.0),
        after.map(|key| key.1.as_str()),
        after.map(|key| key.2.as_str()),
        query_limit,
        include_host,
    ])?;
    let mut decisions = Vec::new();
    while let Some(row) = rows.next()? {
        decisions.push((read_decision_snapshot(row)?, row.get("set_aside")?));
    }
    Ok(inbox_page(decisions, limit))
}

// The project-prefixed index provides ordered keyset pages when urgency buckets are queried separately.
fn load_single_project_inbox_candidates(
    transaction: &Transaction<'_>,
    project: ProjectId,
    state: &str,
    after: Option<&InboxCursorKey>,
    limit: usize,
) -> Result<DecisionInboxPage, StoreError> {
    let mut statement = transaction.prepare(include_str!("single_project_inbox_page.sql"))?;
    let project_id = project.to_string();
    let mut decisions = Vec::with_capacity(limit.saturating_add(1));
    for (urgency_rank, urgency) in [(0_i64, "urgent"), (1_i64, "normal")] {
        if after.is_some_and(|cursor| cursor.0 > urgency_rank) {
            continue;
        }
        let bucket_cursor = after.filter(|cursor| cursor.0 == urgency_rank);
        let remaining = limit.saturating_add(1).saturating_sub(decisions.len());
        let query_limit = i64::try_from(remaining).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        let mut rows = statement.query(params![
            project_id,
            state,
            urgency,
            bucket_cursor.map(|cursor| cursor.1.as_str()),
            bucket_cursor.map(|cursor| cursor.2.as_str()),
            query_limit,
        ])?;
        while let Some(row) = rows.next()? {
            decisions.push((read_decision_snapshot(row)?, row.get("set_aside")?));
        }
        if decisions.len() > limit {
            break;
        }
    }
    Ok(inbox_page(decisions, limit))
}

impl Store {
    /// Reads an authorized decision snapshot, answer and override reasons.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown/out-of-scope decision or malformed persisted data.
    pub fn get_decision(
        &self,
        scope: DecisionReadScope<'_>,
        decision: DecisionId,
    ) -> Result<DecisionRecord, StoreError> {
        let projects = canonical_projects(scope.authorized_projects, scope.include_host)?;
        if scope
            .project
            .map_or(!scope.include_host, |project| !projects.contains(&project))
        {
            return Err(StoreError::Decision(crate::DecisionErrorKind::NotFound));
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let record = load_decision_record(&transaction, scope.project, decision)?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Reads one bounded inbox page for the trusted authorized project set.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, unauthorized projects, or excessive limits.
    pub fn decision_inbox_page(
        &self,
        authorized_projects: &[ProjectId],
        include_host: bool,
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
        limit: usize,
    ) -> Result<DecisionInboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects, include_host)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_ids = validate_read_context(&transaction, &projects)?;
            let state = inbox_state(filter);
            let after = if let Some(after_id) = after_id {
                let id = after_id.to_string();
                let row: Option<(i64, String)> = transaction.query_row(
                    "SELECT CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END,created_at FROM decisions
                     WHERE decision_id=?1 AND (project_id IN (SELECT value FROM json_each(?2)) OR (?3=1 AND project_id IS NULL))",
                    params![id, project_ids, include_host],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).optional()?;
                let (urgency, created_at) = row.ok_or(StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
                Some((urgency, created_at, id))
            } else {
                None
            };
            let page = match (include_host, projects.as_slice()) {
                (false, [project]) => load_single_project_inbox_candidates(
                    &transaction,
                    *project,
                    state,
                    after.as_ref(),
                    limit,
                ),
                _ => load_inbox_candidates(
                    &transaction,
                    (&project_ids, include_host),
                    state,
                    after.as_ref(),
                    limit,
                ),
            }?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads a bounded event history for one decision, paging toward older events by ID.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context, an unauthorized project, or excessive limits.
    pub fn decision_history_page(
        &self,
        authorized_projects: &[ProjectId],
        include_host: bool,
        project: Option<ProjectId>,
        decision: DecisionId,
        before_id: Option<u64>,
        limit: usize,
    ) -> Result<DecisionHistoryPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects, include_host)?;
        if project.map_or(!include_host, |project| !projects.contains(&project)) {
            return Err(StoreError::Decision(crate::DecisionErrorKind::NotFound));
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let before = before_id.map(i64::try_from).transpose().map_err(|_| StoreError::Read(crate::ReadErrorKind::InvalidCursor))?;
            let query_limit = i64::try_from(limit + 1 + usize::from(before.is_some()))
                .map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?;
            let mut statement = transaction.prepare(include_str!("history_page.sql"))?;
            let mut rows = statement.query(params![
                project.map(|id| id.to_string()),
                decision.to_string(),
                before,
                query_limit
            ])?;
            // An inclusive seek finds the cursor in scope before reading older entries.
            if let Some(before) = before
                && !matches!(rows.next()?.map(|row| row.get::<_, i64>(0)).transpose()?, Some(id) if id == before)
            {
                return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
            }
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                let id = row.get::<_, i64>(0)?;
                let at = row.get::<_, String>(1)?;
                let kind = row.get::<_, String>(2)?;
                let kind = match kind.as_str() {
                    "decision_opened" => DecisionActivityKind::Opened,
                    "decision_answered" => DecisionActivityKind::Answered,
                    "decision_cancelled" => DecisionActivityKind::Cancelled,
                    _ => return Err(StoreError::Persistence(crate::PersistenceError::MalformedRecord)),
                };
                items.push(DecisionActivity {
                    id: u64::try_from(id).map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
                    at: crate::parse_timestamp(&at)?,
                    kind,
                    answer_label: row.get(3)?,
                    reason: row.get(4)?,
                });
            }
            let has_more = items.len() > limit;
            items.truncate(limit);
            let next_before_id = has_more.then(|| items.last().map(|item| item.id)).flatten();
            items.reverse();
            drop(rows);
            drop(statement);
            transaction.commit()?;
            Ok(DecisionHistoryPage { items, next_before_id })
        })
    }
}
