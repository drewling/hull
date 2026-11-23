use super::{
    DecisionHistoryPage, DecisionInboxFilter, DecisionInboxPage, DecisionReadScope, DecisionRecord,
    canonical_projects, load_decision_record, validate_page_limit, validate_read_context,
    validate_snapshot_scope,
};
use crate::{Store, StoreError};
use hull_core::{Actor, DecisionActivity, DecisionActivityKind, DecisionId, ProjectId};
use rusqlite::{OptionalExtension, Transaction, params};

type InboxCursorKey = (i64, String, String);

struct InboxFilterQuery {
    state: &'static str,
    holder_json: Option<String>,
    holder_equal: i64,
}

fn inbox_filter_query(
    actor: Actor,
    filter: DecisionInboxFilter,
) -> Result<InboxFilterQuery, StoreError> {
    let actor_json = serde_json::to_string(&actor)?;
    let (state, holder_json, holder_equal) = match filter {
        DecisionInboxFilter::WaitingOnYou => ("open", Some(actor_json), 1),
        DecisionInboxFilter::InProgressElsewhere => ("open", Some(actor_json), 0),
        DecisionInboxFilter::Answered => ("answered", None, 0),
    };
    Ok(InboxFilterQuery {
        state,
        holder_json,
        holder_equal,
    })
}

fn load_inbox_candidates(
    transaction: &Transaction<'_>,
    authorization: (&[ProjectId], bool),
    filter: &InboxFilterQuery,
    after: Option<&InboxCursorKey>,
    limit: usize,
) -> Result<(Vec<hull_core::DecisionSnapshot>, bool), StoreError> {
    let (projects, include_host) = authorization;
    let project_ids = serde_json::to_string(projects)?;
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT d.snapshot_json FROM decisions d
         WHERE (d.project_id IN (SELECT value FROM json_each(?1)) OR (?9=1 AND d.project_id IS NULL)) AND d.state=?2
           AND (?3 IS NULL OR (CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id)>(?3,?4,?5))
           AND (?6 IS NULL OR (?7=1 AND d.current_holder_json=?6) OR (?7=0 AND d.current_holder_json!=?6))
         ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id LIMIT ?8",
    )?;
    let rows = statement.query_map(
        params![
            project_ids,
            filter.state,
            after.map(|key| key.0),
            after.map(|key| key.1.as_str()),
            after.map(|key| key.2.as_str()),
            filter.holder_json.as_deref(),
            filter.holder_equal,
            query_limit,
            include_host,
        ],
        |row| row.get::<_, String>(0),
    )?;
    let mut decisions = rows
        .map(|row| serde_json::from_str(&row?).map_err(StoreError::from))
        .collect::<Result<Vec<hull_core::DecisionSnapshot>, _>>()?;
    drop(statement);
    let has_more = decisions.len() > limit;
    decisions.truncate(limit);
    Ok((decisions, has_more))
}

struct InboxUrgencyQuery<'a> {
    urgency: &'static str,
    after: Option<&'a InboxCursorKey>,
}

fn load_single_project_inbox_group(
    transaction: &Transaction<'_>,
    project: &ProjectId,
    filter: &InboxFilterQuery,
    group: &InboxUrgencyQuery<'_>,
    limit: usize,
) -> Result<Vec<hull_core::DecisionSnapshot>, StoreError> {
    let query_limit = i64::try_from(limit)
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let sql = if group.after.is_some() {
        include_str!("single_project_inbox_after.sql")
    } else {
        include_str!("single_project_inbox_page.sql")
    };
    let mut statement = transaction.prepare(sql)?;
    let project_id = project.to_string();
    let snapshots = if let Some(cursor) = group.after {
        statement
            .query_map(
                params![
                    project_id.as_str(),
                    filter.state,
                    group.urgency,
                    cursor.1.as_str(),
                    cursor.2.as_str(),
                    filter.holder_json.as_deref(),
                    filter.holder_equal,
                    query_limit,
                ],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?
    } else {
        statement
            .query_map(
                params![
                    project_id.as_str(),
                    filter.state,
                    group.urgency,
                    filter.holder_json.as_deref(),
                    filter.holder_equal,
                    query_limit,
                ],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?
    };
    snapshots
        .into_iter()
        .map(|snapshot| serde_json::from_str(&snapshot).map_err(StoreError::from))
        .collect()
}

// The project-prefixed index provides ordered keyset pages when urgency buckets are queried separately.
fn load_single_project_inbox_candidates(
    transaction: &Transaction<'_>,
    project: ProjectId,
    filter: &InboxFilterQuery,
    after: Option<&InboxCursorKey>,
    limit: usize,
) -> Result<(Vec<hull_core::DecisionSnapshot>, bool), StoreError> {
    let mut decisions = Vec::with_capacity(limit.saturating_add(1));
    for (urgency_rank, urgency) in [(0_i64, "urgent"), (1_i64, "normal")] {
        if after.is_some_and(|cursor| cursor.0 > urgency_rank) {
            continue;
        }
        let group = InboxUrgencyQuery {
            urgency,
            after: after.filter(|cursor| cursor.0 == urgency_rank),
        };
        let remaining = limit.saturating_add(1).saturating_sub(decisions.len());
        decisions.extend(load_single_project_inbox_group(
            transaction,
            &project,
            filter,
            &group,
            remaining,
        )?);
        if decisions.len() > limit {
            break;
        }
    }
    let has_more = decisions.len() > limit;
    decisions.truncate(limit);
    Ok((decisions, has_more))
}

impl Store {
    /// Reads an authorized decision snapshot and its creation/update cursors.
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
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let record = load_decision_record(&transaction, scope.project, decision)?;
            validate_snapshot_scope(&transaction, &record.snapshot)?;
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
        actor: Actor,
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
            validate_read_context(&transaction, &projects)?;
            let filter_query = inbox_filter_query(actor, filter)?;
            let after = if let Some(after_id) = after_id {
                let id = after_id.to_string();
                let row: Option<(i64, String)> = transaction.query_row(
                    "SELECT CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END,created_at FROM decisions
                     WHERE decision_id=?1 AND (project_id IN (SELECT value FROM json_each(?2)) OR (?3=1 AND project_id IS NULL))",
                    params![id, serde_json::to_string(&projects)?, include_host],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).optional()?;
                let (urgency, created_at) = row.ok_or(StoreError::InvalidCursor)?;
                Some((urgency, created_at, id))
            } else {
                None
            };
            let (decisions, has_more) = match (include_host, projects.as_slice()) {
                (false, [project]) => load_single_project_inbox_candidates(
                    &transaction,
                    *project,
                    &filter_query,
                    after.as_ref(),
                    limit,
                ),
                _ => load_inbox_candidates(
                    &transaction,
                    (&projects, include_host),
                    &filter_query,
                    after.as_ref(),
                    limit,
                ),
            }?;
            let next = if has_more {
                decisions.last().map(|snapshot| snapshot.request.id)
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionInboxPage {
                decisions,
                next_after_id: next,
            })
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
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE project_id IS ?1 AND decision_id=?2)",
                params![project.map(|id| id.to_string()), decision.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                if before_id.is_some() {
                    return Err(StoreError::InvalidCursor);
                }
                transaction.commit()?;
                return Ok(DecisionHistoryPage {
                    items: Vec::new(),
                    next_before_id: None,
                });
            }
            let before = before_id.map(i64::try_from).transpose().map_err(|_| StoreError::InvalidCursor)?;
            if let Some(before) = before {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM activity WHERE id=?1 AND project_id IS ?2 AND ref_id=?3 AND kind LIKE 'decision_%')",
                    params![before, project.map(|id| id.to_string()), decision.to_string()],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(StoreError::InvalidCursor);
                }
            }
            let query_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let mut statement = transaction.prepare(include_str!("history_page.sql"))?;
            let rows = statement.query_map(params![project.map(|id| id.to_string()), decision.to_string(), before, query_limit], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<String>>(4)?))
            })?;
            let mut items = Vec::new();
            for row in rows {
                let (id, at, kind, answer_label, reason) = row?;
                let kind = match kind.as_str() {
                    "decision_opened" => DecisionActivityKind::Opened,
                    "decision_routed" => DecisionActivityKind::Routed,
                    "decision_answered" => DecisionActivityKind::Answered,
                    "decision_cancelled" => DecisionActivityKind::Cancelled,
                    _ => return Err(StoreError::MalformedRecord),
                };
                items.push(DecisionActivity {
                    id: u64::try_from(id).map_err(|_| StoreError::MalformedRecord)?,
                    at: crate::parse_timestamp(&at)?,
                    kind,
                    answer_label,
                    reason,
                });
            }
            let has_more = items.len() > limit;
            items.truncate(limit);
            let next_before_id = has_more.then(|| items.last().map(|item| item.id)).flatten();
            items.reverse();
            drop(statement);
            transaction.commit()?;
            Ok(DecisionHistoryPage { items, next_before_id })
        })
    }
}
