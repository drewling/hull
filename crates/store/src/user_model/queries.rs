use super::{
    EvidenceEpisodePage, EvidencePageCursor, ModelSourcePage, ModelSourcePageCursor,
    UserModelSnapshot, load_snapshot, to_i64, valid_evidence_page_bytes, valid_page_limit,
    validate_cursor_encoding,
};
use hull_core::{
    EvidenceCursor, EvidenceEpisode, EvidenceEpisodeId, ModelScope, ModelSource, UserModelId,
};
use rusqlite::{TransactionBehavior, params};
use std::collections::{BTreeSet, HashMap};

impl super::super::Store {
    /// Reads one coherent snapshot, including the actual same-log high-water cursor.
    ///
    /// # Errors
    /// Returns an error for malformed persisted values or a model ID already bound to another scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn user_model_snapshot(
        &self,
        model: UserModelId,
        scope: ModelScope,
    ) -> Result<UserModelSnapshot, super::StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Reads a bounded evidence page against a fixed per-model evidence high-water.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for invalid limits, oversized cursors, or a first episode that
    /// cannot fit the requested byte budget. Invalid query-bound cursors are rejected.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn evidence_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<EvidencePageCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<EvidenceEpisodePage, super::StoreError> {
        valid_page_limit(limit)?;
        valid_evidence_page_bytes(max_bytes)?;
        if let Some(cursor) = &cursor {
            validate_cursor_encoding(cursor)?;
            if cursor.model != model || cursor.scope != scope {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let high_water = cursor
                .as_ref()
                .map_or(snapshot.evidence_cursor, |cursor| cursor.high_water);
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            if high_water > snapshot.evidence_cursor
                || after.is_some_and(|after| after > high_water)
            {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
            if let Some(after) = after {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND evidence_cursor=?2 AND evidence_cursor<=?3)",
                    params![model.to_string(), to_i64(after.get())?, to_i64(high_water.get())?],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(super::StoreError::InvalidUserModelCursor);
                }
            }
            let query_limit = i64::try_from(limit.saturating_add(1))
                .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?;
            let mut statement = transaction.prepare(
                "SELECT evidence_cursor,episode_json FROM user_model_episodes WHERE model_id=?1 AND evidence_cursor>?2 AND evidence_cursor<=?3 ORDER BY evidence_cursor LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    model.to_string(),
                    to_i64(after.map_or(0, EvidenceCursor::get))?,
                    to_i64(high_water.get())?,
                    query_limit
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?;
            let mut candidates = Vec::new();
            for row in rows {
                let (sequence, json) = row?;
                candidates.push((
                    EvidenceCursor::new(
                        u64::try_from(sequence).map_err(|source| super::StoreError::caused(super::StoreError::MalformedRecord, source))?,
                    ),
                    serde_json::from_str::<EvidenceEpisode>(&json)?,
                ));
            }
            drop(statement);

            let mut episodes = Vec::new();
            let mut next = None;
            for (index, (sequence, episode)) in candidates.iter().enumerate() {
                if episodes.len() == limit {
                    next = Some(EvidencePageCursor {
                        model,
                        scope: scope.clone(),
                        high_water,
                        after: episodes.last().map(|(sequence, _)| *sequence),
                    });
                    break;
                }
                episodes.push((*sequence, episode.clone()));
                let candidate_next = (index + 1 < candidates.len()).then_some(EvidencePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water,
                    after: Some(*sequence),
                });
                let page = EvidenceEpisodePage {
                    episodes: episodes.iter().map(|(_, episode)| episode.clone()).collect(),
                    high_water,
                    next: candidate_next.clone(),
                    event_cursor,
                };
                if serde_json::to_vec(&page)?.len() > max_bytes {
                    episodes.pop();
                    if episodes.is_empty() {
                        return Err(super::StoreError::LimitExceeded);
                    }
                    next = Some(EvidencePageCursor {
                        model,
                        scope: scope.clone(),
                        high_water,
                        after: episodes.last().map(|(sequence, _)| *sequence),
                    });
                    break;
                }
                next = candidate_next;
            }
            let has_more = next.is_some() || candidates.len() > episodes.len();
            if has_more && next.is_none() {
                next = Some(EvidencePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water,
                    after: episodes.last().map(|(sequence, _)| *sequence),
                });
            }
            let page = EvidenceEpisodePage {
                episodes: episodes.into_iter().map(|(_, episode)| episode).collect(),
                high_water,
                next,
                event_cursor,
            };
            if serde_json::to_vec(&page)?.len() > max_bytes {
                return Err(super::StoreError::LimitExceeded);
            }
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads only the requested evidence identities through the model's unique identity index.
    ///
    /// Removed or forgotten episodes are omitted. The result follows the caller's ID order.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for an empty or oversized ID list, rejects duplicate IDs, and
    /// returns an error for a model bound to a different scope or malformed stored evidence.
    #[allow(clippy::needless_pass_by_value)]
    pub fn evidence_by_ids(
        &self,
        model: UserModelId,
        scope: ModelScope,
        ids: Vec<EvidenceEpisodeId>,
    ) -> Result<Vec<EvidenceEpisode>, super::StoreError> {
        if ids.is_empty() || ids.len() > 32 {
            return Err(super::StoreError::LimitExceeded);
        }
        let unique: BTreeSet<_> = ids.iter().copied().collect();
        if unique.len() != ids.len() {
            return Err(super::StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let _snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let mut values = Vec::with_capacity(ids.len() + 1);
            values.push(model.to_string());
            values.extend(ids.iter().map(ToString::to_string));
            let placeholders = (2..=values.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND episode_id IN ({placeholders})"
            );
            let mut statement = transaction.prepare(&sql)?;
            let rows = statement.query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut found = HashMap::with_capacity(ids.len());
            for row in rows {
                let (id, json) = row?;
                let episode: EvidenceEpisode = serde_json::from_str(&json)?;
                found.insert(id, episode);
            }
            drop(statement);
            transaction.commit()?;
            Ok(ids
                .iter()
                .filter_map(|id| found.remove(&id.to_string()))
                .collect())
        })
    }

    /// Reads a bounded identity-stable source page at a pinned registration boundary.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for an invalid page limit/cursor size and rejects cursors whose
    /// model, scope, high-water, or after-member does not match this query.
    #[allow(clippy::needless_pass_by_value)]
    pub fn model_sources_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<ModelSourcePageCursor>,
        limit: usize,
    ) -> Result<ModelSourcePage, super::StoreError> {
        valid_page_limit(limit)?;
        if let Some(cursor) = &cursor {
            validate_cursor_encoding(cursor)?;
            if cursor.model != model || cursor.scope != scope {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let high_water = cursor
                .as_ref()
                .map_or(snapshot.source_set_revision, |cursor| {
                    cursor.high_water_source_set_revision
                });
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            if high_water > snapshot.source_set_revision {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
            if let Some(after) = after {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM user_model_sources WHERE model_id=?1 AND source_id=?2 AND registered_revision<=?3)",
                    params![model.to_string(), after.to_string(), to_i64(high_water)?],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(super::StoreError::InvalidUserModelCursor);
                }
            }
            let query_limit = i64::try_from(limit.saturating_add(1))
                .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?;
            let mut statement = transaction.prepare(
                "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND registered_revision<=?2 AND (?3 IS NULL OR source_id>?3) ORDER BY source_id LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    model.to_string(),
                    to_i64(high_water)?,
                    after.map(|source| source.to_string()),
                    query_limit
                ],
                |row| row.get::<_, String>(0),
            )?;
            let mut sources = Vec::new();
            for row in rows {
                sources.push(serde_json::from_str::<ModelSource>(&row?)?);
            }
            drop(statement);
            let has_more = sources.len() > limit;
            sources.truncate(limit);
            let next = if has_more {
                sources.last().map(|source| ModelSourcePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water_source_set_revision: high_water,
                    after: Some(source.id()),
                })
            } else {
                None
            };
            let page = ModelSourcePage {
                sources,
                source_set_revision: high_water,
                next,
                event_cursor,
            };
            transaction.commit()?;
            Ok(page)
        })
    }
}
