use super::{
    AdoptImportedEvidenceInput, CorrectUserModelEvidenceInput, RecordEvidenceInput,
    RemoveModelSourceInput, ReplaceUserModelInput, SetLearningControlsInput, UserModelSnapshot,
    advance, advance_n, authorize_actor, changed_receipt, controls_hash, correct_evidence_hash,
    empty_receipt, ensure_model, imported_evidence_hash, journal_scope, load_snapshot, project_id,
    purge_source_content, read_state_controls, record_evidence_hash, removal_hash,
    replacement_hash, require_model, same_record_ignoring_timestamp, to_i64,
    validate_evidence_provenance, validate_imported_batch, validate_revision_evidence,
};
use hull_core::{
    Actor, AggregateId, DomainEvent, EvidenceCursor, EvidenceEpisode, EvidenceTrust, ModelScope,
    ModelSource, ModelStateRevision, SourceStatus, UserModelChange, UserModelEvent, UserModelId,
    UserModelRevision,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl super::super::Store {
    /// Gets or creates the empty aggregate for a caller-resolved, stable model identity.
    ///
    /// This is an idempotent bootstrap operation, not a user choice, so it does not create a
    /// journal event or receipt. Model mutations remain separately authorized and receipted.
    ///
    /// # Errors
    /// Returns an error when the model ID is already bound to another scope, the project is
    /// missing, or the database operation fails.
    pub fn get_or_create_user_model(
        &self,
        model: UserModelId,
        scope: &ModelScope,
    ) -> Result<UserModelSnapshot, super::StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_model(&transaction, model, scope)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, scope, event_cursor)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Appends an owner-authored correction without rewriting its superseded evidence.
    ///
    /// # Errors
    /// Returns an error for invalid correction provenance, a missing/removed source or episode,
    /// stale state, disabled learning, or conflicting command replay.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn correct_user_model_evidence(
        &self,
        input: CorrectUserModelEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = correct_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            let Some(superseded_id) = input.episode.supersedes() else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            if input.episode.actor() != Actor::User
                || input.episode.trust() != EvidenceTrust::ExplicitUser
                || input.episode.origin_event().is_some()
                || input.episode.id() == superseded_id
                || input.episode.scope() != &input.scope
                || input.episode.source() != input.source.id()
                || input.episode.source_revision() != input.source.revision()
                || input.source.scope() != &input.scope
                || input.source.status() != SourceStatus::Active
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            authorize_actor(&transaction, Actor::User, None, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence_cursor, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() || !input.source.permissions().learn() {
                return Err(super::StoreError::ControlBlocked);
            }

            let stored_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored_source) = stored_source else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            let stored_source_value: ModelSource = serde_json::from_str(&stored_source)?;
            if stored_source_value.status() != SourceStatus::Active
                || stored_source_value.id() != input.source.id()
                || stored_source_value.scope() != input.source.scope()
                || stored_source_value.revision() != input.source.revision()
                || stored_source_value.parser_version() != input.source.parser_version()
                || stored_source_value.permissions() != input.source.permissions()
            {
                return Err(super::StoreError::ControlBlocked);
            }

            let superseded_json: Option<String> = transaction
                .query_row(
                    "SELECT episode_json FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2 AND source_id=?3",
                    params![input.model.to_string(), superseded_id.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(superseded_json) = superseded_json else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            let superseded: EvidenceEpisode = serde_json::from_str(&superseded_json)?;
            if superseded.scope() != &input.scope
                || superseded.source() != input.source.id()
                || superseded.source_revision() != input.source.revision()
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }

            let episode_json = serde_json::to_string(&input.episode)?;
            let existing_dedup: Option<(String, String)> = transaction
                .query_row(
                    "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                    params![input.model.to_string(), input.source.id().to_string(), input.episode.dedup_key()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((episode_id, stored_json)) = existing_dedup {
                if episode_id != input.episode.id().to_string() || stored_json != episode_json {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let episode_id_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                params![input.model.to_string(), input.episode.id().to_string()],
                |row| row.get(0),
            )?;
            if episode_id_exists {
                return Err(super::StoreError::CommandPayloadConflict);
            }
            let next_evidence = advance(evidence_cursor.get())?;
            let next_state = advance(state.get())?;
            transaction.execute(
                "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    input.model.to_string(),
                    to_i64(next_evidence)?,
                    input.episode.id().to_string(),
                    input.source.id().to_string(),
                    input.episode.dedup_key(),
                    episode_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(source_set)?,
                    serde_json::to_string(&Actor::User)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                Actor::User,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::EvidenceCorrected {
                    episode: input.episode.id(),
                    supersedes: superseded_id,
                    source: input.source.id(),
                    cursor: EvidenceCursor::new(next_evidence),
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically registers imported sources and records their selected evidence episodes.
    ///
    /// # Errors
    /// Returns an error for invalid provenance, stale state, disabled learning, conflicting
    /// command replay, invalid bounds, or any source/episode mismatch. No partial batch commits.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn adopt_imported_evidence(
        &self,
        input: AdoptImportedEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        validate_imported_batch(&input)?;
        let payload = imported_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                super::replay_receipt(&transaction, input.command_id, &payload)?
            {
                transaction.commit()?;
                return Ok(receipt);
            }
            authorize_actor(&transaction, Actor::User, None, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() {
                return Err(super::StoreError::ControlBlocked);
            }

            let mut sources_to_register = Vec::new();
            let mut episodes_to_insert = Vec::new();
            for source_batch in &input.sources {
                let source = &source_batch.source;
                let source_json = serde_json::to_string(source)?;
                let existing_source: Option<String> = transaction
                    .query_row(
                        "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                        params![input.model.to_string(), source.id().to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(existing_json) = existing_source {
                    if !same_record_ignoring_timestamp(&existing_json, &source_json)? {
                        return Err(super::StoreError::CommandPayloadConflict);
                    }
                } else {
                    sources_to_register.push((source, source_json));
                }
                for episode in &source_batch.episodes {
                    let episode_json = serde_json::to_string(episode)?;
                    let existing: Option<(String, String)> = transaction
                        .query_row(
                            "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                            params![input.model.to_string(), source.id().to_string(), episode.dedup_key()],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?;
                    if let Some((episode_id, stored_json)) = existing {
                        if episode_id != episode.id().to_string()
                            || !same_record_ignoring_timestamp(&stored_json, &episode_json)?
                        {
                            return Err(super::StoreError::CommandPayloadConflict);
                        }
                    } else {
                        let id_exists: bool = transaction.query_row(
                            "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                            params![input.model.to_string(), episode.id().to_string()],
                            |row| row.get(0),
                        )?;
                        if id_exists {
                            return Err(super::StoreError::CommandPayloadConflict);
                        }
                        episodes_to_insert.push((source, episode, episode_json));
                    }
                }
            }

            if episodes_to_insert.is_empty() {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }

            let next_source_set = advance_n(source_set, sources_to_register.len())?;
            let next_evidence = advance_n(evidence.get(), episodes_to_insert.len())?;
            let next_state = advance(state.get())?;
            for (index, (source, source_json)) in sources_to_register.iter().enumerate() {
                transaction.execute(
                    "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
                    params![
                        input.model.to_string(),
                        source.id().to_string(),
                        to_i64(source_set + u64::try_from(index + 1).map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?)?,
                        source_json,
                    ],
                )?;
            }
            let mut first_cursor = None;
            let mut last_cursor = None;
            for (index, (source, episode, episode_json)) in episodes_to_insert.iter().enumerate() {
                let evidence_cursor = EvidenceCursor::new(
                    evidence.get() + u64::try_from(index + 1).map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?,
                );
                transaction.execute(
                    "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        input.model.to_string(),
                        to_i64(evidence_cursor.get())?,
                        episode.id().to_string(),
                        source.id().to_string(),
                        episode.dedup_key(),
                        episode_json,
                    ],
                )?;
                let version = super::next_aggregate_version(
                    &transaction,
                    "user_model",
                    &input.model.to_string(),
                )?;
                let event_cursor = super::append_event_with_scope(
                    &transaction,
                    journal_scope(&input.scope)?,
                    AggregateId::UserModel(input.model),
                    version,
                    input.command_id,
                    Actor::User,
                    DomainEvent::UserModelChanged {
                        change: UserModelChange {
                            command: input.command_id,
                            actor: Actor::User,
                            scope: input.scope.clone(),
                            state_revision: ModelStateRevision::new(next_state),
                            occurred_at: hull_core::Timestamp::now(),
                            event: UserModelEvent::EvidenceRecorded {
                                episode: episode.id(),
                                source: source.id(),
                                cursor: evidence_cursor,
                            },
                        },
                    },
                )?;
                first_cursor.get_or_insert(event_cursor);
                last_cursor = Some(event_cursor);
            }
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(next_source_set)?,
                    serde_json::to_string(&Actor::User)?,
                ],
            )?;
            let receipt = super::CommitReceipt {
                command_id: input.command_id,
                first_cursor,
                last_cursor,
                task: None,
                queue_item: None,
            };
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records one provenance-linked episode and its source in the same transaction.
    ///
    /// # Errors
    /// Returns an error for replay conflicts, stale model state, invalid trust/provenance,
    /// unauthorized actors, mismatched source pins, or a disabled learning permission.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn record_evidence(
        &self,
        input: RecordEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = record_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.source.scope() != &input.scope
                || input.episode.scope() != &input.scope
                || input.source.id() != input.episode.source()
                || input.source.revision() != input.episode.source_revision()
                || input.episode.actor() != input.actor
                || input.source.status() != SourceStatus::Active
                || input.episode.trust() == EvidenceTrust::ImportedAttributed
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            authorize_actor(&transaction, input.actor, input.fence, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() || !input.source.permissions().learn() {
                return Err(super::StoreError::ControlBlocked);
            }
            validate_evidence_provenance(&transaction, &input)?;

            let existing_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let registering_source = if let Some(existing_json) = existing_source {
                let existing: ModelSource = serde_json::from_str(&existing_json)?;
                if existing.id() != input.source.id()
                    || existing.scope() != input.source.scope()
                    || existing.revision() != input.source.revision()
                    || existing.parser_version() != input.source.parser_version()
                    || existing.permissions() != input.source.permissions()
                    || existing.status() != SourceStatus::Active
                {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                false
            } else {
                true
            };

            let episode_json = serde_json::to_string(&input.episode)?;
            let existing_dedup: Option<(String, String)> = transaction
                .query_row(
                    "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                    params![input.model.to_string(), input.source.id().to_string(), input.episode.dedup_key()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((episode_id, stored_json)) = existing_dedup {
                if episode_id != input.episode.id().to_string() || stored_json != episode_json {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let episode_id_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                params![input.model.to_string(), input.episode.id().to_string()],
                |row| row.get(0),
            )?;
            if episode_id_exists {
                return Err(super::StoreError::CommandPayloadConflict);
            }

            let next_evidence = advance(evidence.get())?;
            let next_source_set = if registering_source {
                advance(source_set)?
            } else {
                source_set
            };
            let next_state = if registering_source {
                advance(state.get())?
            } else {
                state.get()
            };
            if registering_source {
                transaction.execute(
                    "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
                    params![
                        input.model.to_string(),
                        input.source.id().to_string(),
                        to_i64(next_source_set)?,
                        serde_json::to_string(&input.source)?
                    ],
                )?;
            }
            transaction.execute(
                "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    input.model.to_string(),
                    to_i64(next_evidence)?,
                    input.episode.id().to_string(),
                    input.source.id().to_string(),
                    input.episode.dedup_key(),
                    episode_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(next_source_set)?,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::EvidenceRecorded {
                    episode: input.episode.id(),
                    source: input.source.id(),
                    cursor: EvidenceCursor::new(next_evidence),
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Changes the explicit learn/use controls using user-only state compare-and-swap.
    ///
    /// # Errors
    /// Returns an error for non-user actors, changed-payload replay, stale state, or invalid scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn set_learning_controls(
        &self,
        input: SetLearningControlsInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = controls_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.actor != Actor::User {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            if input.expected_state.get() == 0 {
                ensure_model(&transaction, input.model, &input.scope)?;
            } else {
                require_model(&transaction, input.model, &input.scope)?;
            }
            let (state, _, _, controls, _) = read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if controls == input.controls {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let next_state = advance(state.get())?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,controls_json=?3,last_actor_json=?4 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    serde_json::to_string(&input.controls)?,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            if controls.learn_enabled() != input.controls.learn_enabled() {
                transaction.execute(
                    "UPDATE user_behavior_cursors
                     SET control_revision=control_revision+1,
                         enable_cursor=CASE WHEN ?2 THEN MAX(enable_cursor, COALESCE((SELECT MAX(events.cursor) FROM events WHERE events.project_id=user_behavior_cursors.project_id),0)) ELSE enable_cursor END,
                         checkpoint_cursor=CASE WHEN ?2 THEN MAX(checkpoint_cursor, COALESCE((SELECT MAX(events.cursor) FROM events WHERE events.project_id=user_behavior_cursors.project_id),0)) ELSE checkpoint_cursor END,
                         checkpoint_revision=checkpoint_revision+CASE WHEN ?2 AND checkpoint_cursor < COALESCE((SELECT MAX(events.cursor) FROM events WHERE events.project_id=user_behavior_cursors.project_id),0) THEN 1 ELSE 0 END
                     WHERE model_id=?1",
                    params![input.model.to_string(), input.controls.learn_enabled()],
                )?;
            }
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::LearningControlsChanged {
                    controls: input.controls,
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists a validated model revision against exact state, evidence, and lineage pins.
    ///
    /// # Errors
    /// Returns an error for replay conflicts, stale pins, invalid generation provenance,
    /// unauthorized actors, missing evidence, or disabled model-use permissions.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn replace_user_model(
        &self,
        input: ReplaceUserModelInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = replacement_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            let revision = &input.revision;
            let model = revision.model();
            let scope = revision.scope();
            authorize_actor(&transaction, input.actor, input.fence, scope)?;
            require_model(&transaction, model, scope)?;
            let (state, evidence_cursor, _, controls, _) =
                read_state_controls(&transaction, model)?;
            if revision.expected_state() != state {
                return Err(super::StoreError::RevisionConflict);
            }
            if revision.evidence_cursor() != evidence_cursor
                || !controls.use_enabled()
                || !controls.learn_enabled()
            {
                return Err(super::StoreError::RevisionConflict);
            }
            // A removed source can invalidate the currently usable revision without erasing
            // committed lineage. Continue from the latest retained revision, not the active
            // pointer, which intentionally becomes NULL on invalidation.
            let latest_revision: Option<UserModelRevision> = transaction
                .query_row(
                    "SELECT revision_json FROM user_model_revisions WHERE model_id=?1 ORDER BY revision_number DESC LIMIT 1",
                    [model.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|json| serde_json::from_str(&json).map_err(super::StoreError::from))
                .transpose()?;
            let expected_previous = latest_revision.as_ref().map(UserModelRevision::id);
            let expected_number = latest_revision
                .as_ref()
                .map_or(1, |previous| previous.revision().get().saturating_add(1));
            if revision.previous() != expected_previous
                || revision.revision().get() != expected_number
                || revision.policy_revision() == 0
            {
                return Err(super::StoreError::RevisionConflict);
            }
            validate_revision_evidence(&transaction, model, revision)?;
            let project = project_id(scope).map(|project| project.to_string());
            let generation_valid: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN attempts a ON a.run_id=r.id WHERE r.id=?1 AND a.attempt_id=?2 AND r.state='completed' AND a.state='completed' AND (?3 IS NULL OR r.project_id=?3))",
                params![revision.generation_run().to_string(), revision.generation_attempt().to_string(), project],
                |row| row.get(0),
            )?;
            if !generation_valid {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            let next_state = advance(state.get())?;
            let revision_json = serde_json::to_string(revision)?;
            transaction.execute(
                "INSERT INTO user_model_revisions(model_id,revision_id,revision_number,previous_revision_id,revision_json) VALUES(?1,?2,?3,?4,?5)",
                params![
                    model.to_string(),
                    revision.id().to_string(),
                    to_i64(revision.revision().get())?,
                    revision.previous().map(|previous| previous.to_string()),
                    revision_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,active_revision_id=?3,last_actor_json=?4 WHERE model_id=?1",
                params![
                    model.to_string(),
                    to_i64(next_state)?,
                    revision.id().to_string(),
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            transaction.execute(
                "DELETE FROM user_model_revisions WHERE model_id=?1 AND revision_id NOT IN (?2,?3)",
                params![
                    model.to_string(),
                    revision.id().to_string(),
                    revision.previous().map(|previous| previous.to_string()).unwrap_or_default()
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                model,
                scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::ModelReplaced {
                    model,
                    revision: revision.id(),
                    previous: revision.previous(),
                    evidence_cursor,
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Removes a source and atomically purges its evidence and dependent retained revisions.
    ///
    /// # Errors
    /// Returns an error for a non-user actor, changed-payload replay, stale state, or bad scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn remove_model_source(
        &self,
        input: RemoveModelSourceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = removal_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.actor != Actor::User {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            require_model(&transaction, input.model, &input.scope)?;
            let (state, _, source_set, _, active_revision_id) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            let stored_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored_source) = stored_source else {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            };
            let source: ModelSource = serde_json::from_str(&stored_source)?;
            if source.status() == SourceStatus::Removed {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let removed = ModelSource::new(
                source.id(),
                source.scope().clone(),
                source.revision().clone(),
                source.parser_version().to_owned(),
                source.permissions().clone(),
                SourceStatus::Removed,
                source.recorded_at(),
            )
            .map_err(|source| super::StoreError::caused(super::StoreError::MalformedRecord, source))?;
            let invalidate = purge_source_content(
                &transaction,
                input.model,
                input.source,
                active_revision_id.as_deref(),
            )?;
            transaction.execute(
                "DELETE FROM user_behavior_cursors WHERE model_id=?1 AND source_id=?2",
                params![input.model.to_string(), input.source.to_string()],
            )?;
            transaction.execute(
                "UPDATE user_model_sources SET source_json=?3 WHERE model_id=?1 AND source_id=?2",
                params![input.model.to_string(), input.source.to_string(), serde_json::to_string(&removed)?],
            )?;
            let next_state = advance(state.get())?;
            let next_source_set = advance(source_set)?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,source_set_revision=?3,active_revision_id=CASE WHEN ?4 THEN NULL ELSE active_revision_id END,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_source_set)?,
                    invalidate,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::ModelSourceRemoved { source: input.source },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
