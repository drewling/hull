use super::{
    DecisionHistoryPage, DecisionInboxFilter, DecisionInboxPage, DecisionRecord,
    canonical_projects, load_decision_record, validate_page_limit, validate_read_context,
    validate_snapshot_scope,
};
use crate::{Store, StoreError};
use hull_core::{Actor, DecisionId, EventEnvelope, ProjectId};
use rusqlite::{OptionalExtension as _, Transaction, params};

fn load_inbox_candidates(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
    actor: Actor,
    filter: DecisionInboxFilter,
    after_id: Option<DecisionId>,
    limit: usize,
) -> Result<(Vec<hull_core::DecisionSnapshot>, bool), StoreError> {
    let actor_json = serde_json::to_string(&actor)?;
    let (state, holder) = match filter {
        DecisionInboxFilter::WaitingOnYou => ("open", Some((actor_json.as_str(), true))),
        DecisionInboxFilter::InProgressElsewhere => ("open", Some((actor_json.as_str(), false))),
        DecisionInboxFilter::Answered => ("answered", None),
    };
    let project_ids = serde_json::to_string(projects)?;
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let holder_json = holder.map(|(value, _)| value);
    let holder_equal = holder.map_or(0, |(_, equal)| i64::from(equal));
    let mut statement = transaction.prepare(
        "SELECT d.snapshot_json FROM decisions d
         WHERE d.project_id IN (SELECT value FROM json_each(?1)) AND d.state=?2
           AND (?3 IS NULL OR (
             (CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)>(SELECT CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END FROM decisions WHERE decision_id=?3)
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=(SELECT CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END FROM decisions WHERE decision_id=?3) AND d.created_at>(SELECT created_at FROM decisions WHERE decision_id=?3))
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=(SELECT CASE urgency WHEN 'urgent' THEN 0 ELSE 1 END FROM decisions WHERE decision_id=?3) AND d.created_at=(SELECT created_at FROM decisions WHERE decision_id=?3) AND d.decision_id>?3)))
           AND (?4 IS NULL OR (?5=1 AND d.current_holder_json=?4) OR (?5=0 AND d.current_holder_json!=?4))
         ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id LIMIT ?6",
    )?;
    let rows = statement.query_map(
        params![
            project_ids,
            state,
            after_id.map(|id| id.to_string()),
            holder_json,
            holder_equal,
            query_limit,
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

impl Store {
    /// Resolves the project scope for a local-user decision command before Runtime prepares
    /// related work. The answer command still performs authoritative state and actor checks in
    /// its own transaction.
    ///
    /// # Errors
    /// Returns `DecisionNotFound` when no snapshot exists, or a Store error for malformed data.
    pub fn decision_project_for_answer(
        &self,
        decision: DecisionId,
    ) -> Result<ProjectId, StoreError> {
        self.with_connection(|connection| {
            let snapshot_json: Option<String> = connection
                .query_row(
                    "SELECT snapshot_json FROM decisions WHERE decision_id=?1",
                    [decision.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(snapshot_json) = snapshot_json else {
                return Err(StoreError::DecisionNotFound);
            };
            let snapshot: hull_core::DecisionSnapshot = serde_json::from_str(&snapshot_json)?;
            Ok(snapshot.request.scope.project())
        })
    }

    /// Reads an authorized decision snapshot and its creation/update cursors.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown/out-of-scope decision or malformed persisted data.
    pub fn get_decision(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<DecisionRecord, StoreError> {
        let projects = canonical_projects(authorized_projects)?;
        if !projects.contains(&project) {
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let record = load_decision_record(&transaction, project, decision)?;
            validate_snapshot_scope(&transaction, &record.snapshot)?;
            let _ = actor;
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
        filter: DecisionInboxFilter,
        after_id: Option<DecisionId>,
        limit: usize,
    ) -> Result<DecisionInboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            if let Some(after_id) = after_id {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM decisions WHERE decision_id=?1 AND project_id IN (SELECT value FROM json_each(?2)))",
                    params![after_id.to_string(), serde_json::to_string(&projects)?],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(StoreError::InvalidDecisionCursor);
                }
            }
            let (decisions, has_more) = load_inbox_candidates(
                &transaction,
                &projects,
                actor,
                filter,
                after_id,
                limit,
            )?;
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
        _actor: Actor,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        decision: DecisionId,
        before_id: Option<hull_core::EventId>,
        limit: usize,
    ) -> Result<DecisionHistoryPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        if !projects.contains(&project) {
            return Err(StoreError::DecisionNotFound);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM decisions WHERE project_id=?1 AND decision_id=?2)",
                params![project.to_string(), decision.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                if before_id.is_some() {
                    return Err(StoreError::InvalidDecisionCursor);
                }
                transaction.commit()?;
                return Ok(DecisionHistoryPage {
                    events: Vec::new(),
                    next_before_id: None,
                });
            }
            if let Some(before_id) = before_id {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE event_id=?1 AND project_id=?2 AND json_extract(payload,'$.event.kind') IN ('decision_created','decision_route_advanced','decision_answered','decision_cancelled') AND json_extract(payload,'$.event.data.snapshot.request.id')=?3)",
                    params![before_id.to_string(), project.to_string(), decision.to_string()],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(StoreError::InvalidDecisionCursor);
                }
            }
            let query_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let rows = {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events
                     WHERE project_id=?1 AND (?2 IS NULL OR cursor<(SELECT cursor FROM events WHERE event_id=?2))
                       AND json_extract(payload,'$.event.kind') IN ('decision_created','decision_route_advanced','decision_answered','decision_cancelled')
                       AND json_extract(payload,'$.event.data.snapshot.request.id')=?3
                     ORDER BY cursor DESC LIMIT ?4",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        before_id.map(|id| id.to_string()),
                        decision.to_string(),
                        query_limit,
                    ],
                    |row| row.get::<_, String>(0),
                )?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut events = rows
                .into_iter()
                .map(|json| serde_json::from_str(&json).map_err(StoreError::from))
                .collect::<Result<Vec<EventEnvelope>, _>>()?;
            let has_more = events.len() > limit;
            events.truncate(limit);
            let next_before_id = has_more.then(|| events.last().map(|event| event.id)).flatten();
            events.reverse();
            transaction.commit()?;
            Ok(DecisionHistoryPage {
                events,
                next_before_id,
            })
        })
    }
}
