use super::{
    DecisionHistoryCursor, DecisionHistoryPage, DecisionInboxAfter, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionModelProposalReceipt, DecisionOutboxCursor,
    DecisionOutboxPage, DecisionRecord, ModelProposalReplayKey, canonical_projects,
    load_decision_record, notification_for_event, proposal_from_receipt,
    resolve_read_proposal_status, validate_context_cursor, validate_event_after,
    validate_high_water, validate_history_after, validate_inbox_after, validate_page_limit,
    validate_read_context, validate_snapshot_scope,
};
use crate::{Store, StoreError};
use hull_core::{Actor, DecisionId, EventCursor, EventEnvelope, ProjectId};
use rusqlite::{OptionalExtension, Transaction, params};

fn load_inbox_candidates(
    transaction: &Transaction<'_>,
    projects: &[ProjectId],
    actor: Actor,
    filter: DecisionInboxFilter,
    high_water: EventCursor,
    after: Option<&DecisionInboxAfter>,
    limit: usize,
) -> Result<(Vec<hull_core::DecisionSnapshot>, bool), StoreError> {
    let actor_json = serde_json::to_string(&actor)?;
    let (state, holder) = match filter {
        DecisionInboxFilter::WaitingOnYou => ("open", Some((actor_json.as_str(), true))),
        DecisionInboxFilter::InProgressElsewhere => ("open", Some((actor_json.as_str(), false))),
        DecisionInboxFilter::Answered => ("answered", None),
    };
    let (after_rank, after_created, after_id) = after.map_or((None, None, None), |after| {
        (
            Some(match after.urgency {
                hull_core::DecisionUrgency::Urgent => 0,
                hull_core::DecisionUrgency::Normal => 1,
            }),
            Some(after.created_at.as_utc().to_rfc3339()),
            Some(after.decision.to_string()),
        )
    });
    let project_ids = serde_json::to_string(projects)?;
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let holder_json = holder.map(|(value, _)| value);
    let holder_equal = holder.map_or(0, |(_, equal)| i64::from(equal));
    let mut statement = transaction.prepare(
        "SELECT snapshot_json FROM decision_snapshots d
         WHERE d.project_id IN (SELECT value FROM json_each(?1)) AND d.cursor=(
             SELECT MAX(d2.cursor) FROM decision_snapshots d2
             WHERE d2.project_id=d.project_id AND d2.decision_id=d.decision_id AND d2.cursor<=?2
         ) AND d.state=?3
           AND (?4 IS NULL OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)>?4
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=?4 AND d.created_at>?5)
             OR ((CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END)=?4 AND d.created_at=?5 AND d.decision_id>?6)))
           AND (?7 IS NULL OR (?8=1 AND d.current_holder_json=?7) OR (?8=0 AND d.current_holder_json!=?7))
         ORDER BY CASE d.urgency WHEN 'urgent' THEN 0 ELSE 1 END,d.created_at,d.decision_id LIMIT ?9",
    )?;
    let rows = statement.query_map(
        params![
            project_ids,
            i64::try_from(high_water.get())
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
            state,
            after_rank,
            after_created,
            after_id,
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
                    "SELECT snapshot_json FROM decision_snapshots WHERE decision_id=?1 ORDER BY cursor DESC LIMIT 1",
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
            let mut record = load_decision_record(&transaction, project, decision)?;
            validate_snapshot_scope(&transaction, &record.snapshot)?;
            resolve_read_proposal_status(&transaction, &mut record.snapshot)?;
            let _ = actor;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Returns the committed proposal for an exact generation request before Runtime calls a provider.
    ///
    /// The lookup uses the command receipt primary key and the event cursor primary key. It never
    /// scans the journal, and a reused command with different immutable inputs conflicts.
    ///
    /// # Errors
    /// Returns an error when persisted receipts or events are malformed or the database fails.
    pub fn decision_model_proposal_replay(
        &self,
        command_id: hull_core::CommandId,
        replay_key: &ModelProposalReplayKey,
    ) -> Result<Option<DecisionModelProposalReceipt>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let proposal = proposal_from_receipt(&transaction, command_id, replay_key)?;
            let result = proposal
                .map(|proposal| {
                    let json: String = transaction.query_row(
                        "SELECT receipt_json FROM receipts WHERE command_id=?1",
                        [command_id.to_string()],
                        |row| row.get(0),
                    )?;
                    Ok::<_, StoreError>(DecisionModelProposalReceipt {
                        receipt: serde_json::from_str(&json)?,
                        proposal,
                    })
                })
                .transpose()?;
            transaction.commit()?;
            Ok(result)
        })
    }
    /// Reads one fixed-high-water inbox page for the trusted authorized project set.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, unauthorized projects, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_inbox_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        filter: DecisionInboxFilter,
        cursor: Option<DecisionInboxCursor>,
        limit: usize,
    ) -> Result<DecisionInboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let high_water = match &cursor {
                Some(cursor) => {
                    validate_context_cursor(
                        &transaction,
                        actor,
                        &projects,
                        cursor.high_water,
                        cursor.actor == actor
                            && cursor.authorized_projects == projects
                            && cursor.filter == filter,
                    )?;
                    if let Some(after) = &cursor.after {
                        validate_inbox_after(
                            &transaction,
                            &projects,
                            actor,
                            filter,
                            cursor.high_water,
                            after,
                        )?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after.as_ref());
            let (mut decisions, has_more) = load_inbox_candidates(
                &transaction,
                &projects,
                actor,
                filter,
                high_water,
                after,
                limit,
            )?;
            for snapshot in &mut decisions {
                resolve_read_proposal_status(&transaction, snapshot)?;
            }
            let next = if has_more {
                decisions.last().map(|snapshot| DecisionInboxCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    filter,
                    high_water,
                    after: Some(DecisionInboxAfter {
                        urgency: snapshot.request.urgency,
                        created_at: snapshot.request.created_at,
                        decision: snapshot.request.id,
                    }),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionInboxPage {
                decisions,
                high_water,
                next,
            })
        })
    }

    /// Reads a bounded, actor/project-context-bound event history for one decision.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, an unauthorized project, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_history_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        decision: DecisionId,
        cursor: Option<DecisionHistoryCursor>,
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
            let high_water = match &cursor {
                Some(cursor) => {
                    if cursor.actor != actor
                        || cursor.authorized_projects != projects
                        || cursor.project != project
                        || cursor.decision != decision
                    {
                        return Err(StoreError::InvalidDecisionCursor);
                    }
                    validate_high_water(&transaction, cursor.high_water)?;
                    if let Some(after) = cursor.after {
                        validate_history_after(
                            &transaction,
                            project,
                            decision,
                            cursor.high_water,
                            after,
                        )?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            let query_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let rows = {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events
                     WHERE project_id=?1 AND cursor<=?2 AND cursor>?3
                       AND json_extract(payload,'$.aggregate.kind')='decision'
                       AND json_extract(payload,'$.aggregate.id')=?4
                     ORDER BY cursor LIMIT ?5",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        i64::try_from(high_water.get()).map_err(|source| StoreError::caused(
                            StoreError::LimitExceeded,
                            source
                        ))?,
                        i64::try_from(after.map_or(0, EventCursor::get)).map_err(|source| {
                            StoreError::caused(StoreError::LimitExceeded, source)
                        })?,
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
            let next = if has_more {
                events.last().map(|event| DecisionHistoryCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    project,
                    decision,
                    high_water,
                    after: Some(event.cursor),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionHistoryPage {
                events,
                high_water,
                next,
            })
        })
    }

    /// Reads generic notification metadata from decision events without exposing decision content.
    ///
    /// Event enumeration is frozen at the cursor high-water. Eligibility is recomputed as current
    /// descriptive state and is not a dispatch authorization or acknowledgement.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid context/cursors, unauthorized projects, or excessive limits.
    // Cursor values are owned page tokens at this Store boundary; the read transaction only borrows them.
    #[allow(
        clippy::needless_pass_by_value,
        reason = "The paging command owns its actor and cursor values while validating and reading one snapshot."
    )]
    pub fn decision_outbox_page(
        &self,
        actor: Actor,
        authorized_projects: &[ProjectId],
        cursor: Option<DecisionOutboxCursor>,
        limit: usize,
    ) -> Result<DecisionOutboxPage, StoreError> {
        validate_page_limit(limit)?;
        let projects = canonical_projects(authorized_projects)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_read_context(&transaction, &projects)?;
            let high_water = match &cursor {
                Some(cursor) => {
                    if cursor.actor != actor || cursor.authorized_projects != projects {
                        return Err(StoreError::InvalidDecisionCursor);
                    }
                    validate_high_water(&transaction, cursor.high_water)?;
                    if let Some(after) = cursor.after {
                        validate_event_after(&transaction, &projects, cursor.high_water, after)?;
                    }
                    cursor.high_water
                }
                None => crate::current_cursor(&transaction)?,
            };
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            let mut scanned = Vec::new();
            let per_project_limit = i64::try_from(limit + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            for project in &projects {
                let mut statement = transaction.prepare(
                    "SELECT payload FROM events
                     WHERE project_id=?1 AND cursor<=?2 AND cursor>?3
                       AND json_extract(payload,'$.aggregate.kind')='decision'
                     ORDER BY cursor LIMIT ?4",
                )?;
                let rows = statement.query_map(
                    params![
                        project.to_string(),
                        i64::try_from(high_water.get()).map_err(|source| StoreError::caused(
                            StoreError::LimitExceeded,
                            source
                        ))?,
                        i64::try_from(after.map_or(0, EventCursor::get)).map_err(|source| {
                            StoreError::caused(StoreError::LimitExceeded, source)
                        })?,
                        per_project_limit,
                    ],
                    |row| row.get::<_, String>(0),
                )?;
                for row in rows {
                    scanned.push(serde_json::from_str::<EventEnvelope>(&row?)?);
                }
            }
            scanned.sort_by_key(|event| event.cursor);
            let has_more = scanned.len() > limit;
            let last_scanned = scanned
                .get(limit.saturating_sub(1))
                .map(|event| event.cursor);
            scanned.truncate(limit);
            let mut notifications = Vec::new();
            for event in &scanned {
                if let Some(notification) = notification_for_event(&transaction, event)? {
                    notifications.push(notification);
                }
            }
            let next = if has_more {
                last_scanned.map(|after| DecisionOutboxCursor {
                    actor,
                    authorized_projects: projects.clone(),
                    high_water,
                    after: Some(after),
                })
            } else {
                None
            };
            transaction.commit()?;
            Ok(DecisionOutboxPage {
                notifications,
                high_water,
                next,
            })
        })
    }
}
