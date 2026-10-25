mod import;
mod matcher;
mod proposals;
mod rewrite;

use hull_core::{
    Actor, ContentHash, DecisionResponsePayload, DecisionValue, EventCursor, EvidenceEpisode,
    EvidenceEpisodeId, EvidenceEpisodeInput, EvidenceTrust, LearningControls, ModelScope,
    ModelSource, ModelSourceId, ModelStateRevision, ProjectRelativePath, SourceRevision,
    SourceStatus, UserModelId,
};
use hull_store::{
    AdoptImportedEvidenceInput, CorrectUserModelEvidenceInput, EvidenceEpisodePage,
    EvidencePageCursor, ImportedEvidenceSource, ModelSourcePage, ModelSourcePageCursor,
    RecordEvidenceInput, RemoveModelSourceInput, SetLearningControlsInput, UserModelSnapshot,
};
use std::{collections::BTreeSet, path::PathBuf};

pub use import::{
    ImportAdoptionSelection, ImportCandidate, ImportCandidateState, ImportParseError,
    ImportPreview, ImportSourcePreview, parse_import_bytes, preview_selected_files,
    read_selected_file,
};
pub use matcher::{
    BehaviorPair, ConversationMessage, MessageRole, extract_behavior_pairs, is_decision_proposal,
};
pub use proposals::{GenerateDecisionProposalInput, TransitionDecisionProposalInput};
pub use rewrite::{RewriteUserModelInput, RewriteUserModelOutcome};

impl crate::Runtime {
    /// Gets or creates the stable default user model for an owner-global or project scope.
    ///
    /// The model identity is a `UUIDv5` derived from a fixed Hull namespace and the scope, so app
    /// callers never create or persist their own model ID. The Store initializes an empty model
    /// aggregate on first access without a schema migration.
    ///
    /// # Errors
    /// Returns a Store error for an invalid scope/project or `ShuttingDown` if Runtime is unavailable.
    pub async fn get_or_create_default_user_model(
        &self,
        scope: ModelScope,
    ) -> Result<UserModelSnapshot, crate::RuntimeError> {
        let model = default_user_model_id(&scope);
        self.store_call(move |store| store.get_or_create_user_model(model, &scope))
            .await
    }

    /// Records a direct owner correction of one existing evidence episode.
    ///
    /// The Store verifies the active source and superseded episode in one transaction, records
    /// the correction as explicit user evidence, and leaves the original episode unchanged.
    ///
    /// # Errors
    /// Returns a Store error for stale state, disabled learning, invalid provenance, or a missing
    /// or removed source/episode, or `ShuttingDown` if the Runtime is unavailable.
    pub async fn correct_user_model(
        &self,
        input: CorrectUserModelEvidenceInput,
    ) -> Result<hull_store::CommitReceipt, crate::RuntimeError> {
        self.store_call(move |store| store.correct_user_model_evidence(input))
            .await
    }

    /// Reads selected local files into a preview without adopting candidates or contacting a provider.
    ///
    /// # Errors
    /// Returns [`ImportParseError::EmptySelection`] or [`ImportParseError::TooManyFiles`] for an
    /// invalid selection, or `ShuttingDown` if the Runtime is unavailable.
    pub async fn preview_user_model_import(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<ImportPreview, crate::RuntimeError> {
        self.blocking_call(move || {
            preview_selected_files(&paths).map_err(crate::RuntimeError::UserModelImport)
        })
        .await
    }

    /// Revalidates a local preview and atomically adopts explicitly selected structured decisions.
    ///
    /// Adoption only accepts versioned JSONL decisions. Plain-text candidates remain preview-only.
    /// The caller must explicitly provide learning and disclosure permissions for each source.
    ///
    /// # Errors
    /// Returns a fixed import error for changed or ineligible sources, invalid user-model input,
    /// a Store conflict for stale state or disabled learning, or `ShuttingDown` if unavailable.
    #[allow(clippy::too_many_arguments)]
    pub async fn adopt_user_model_import(
        &self,
        command_id: hull_core::CommandId,
        model: UserModelId,
        scope: ModelScope,
        expected_state: ModelStateRevision,
        paths: Vec<PathBuf>,
        preview: ImportPreview,
        selections: Vec<ImportAdoptionSelection>,
    ) -> Result<hull_store::CommitReceipt, crate::RuntimeError> {
        let build_scope = scope.clone();
        let sources = self
            .blocking_call(move || {
                build_import_adoption_sources(&build_scope, &paths, &preview, selections)
            })
            .await?;
        self.store_call(move |store| {
            store.adopt_imported_evidence(AdoptImportedEvidenceInput {
                command_id,
                model,
                scope,
                expected_state,
                sources,
            })
        })
        .await
    }

    /// Ingests at most one new committed, manually answered text choice from the project journal.
    ///
    /// Non-manual answers, non-text responses, and unrelated events are skipped. To keep each
    /// evidence write independently bounded and replayable, a page containing multiple eligible
    /// answers advances only through the first one; call again with the returned cursor to continue.
    /// Replaying a page is deduplicated by its originating event identity.
    ///
    /// # Errors
    /// Returns a Store error for invalid scope, source, cursor or stale model state, a value error
    /// for malformed evidence, or `ShuttingDown` if the Runtime is unavailable.
    #[allow(clippy::too_many_arguments)]
    pub async fn ingest_user_behavior(
        &self,
        command_id: hull_core::CommandId,
        model: UserModelId,
        scope: ModelScope,
        source: ModelSource,
        after: EventCursor,
        expected_state: hull_core::ModelStateRevision,
        limit: usize,
    ) -> Result<BehaviorIngestionProgress, crate::RuntimeError> {
        if !(1..=100).contains(&limit) {
            return Err(crate::RuntimeError::InvalidUserModelInput);
        }
        let project = match scope {
            ModelScope::Project(project) => project,
            ModelScope::OwnerGlobal => return Err(crate::RuntimeError::InvalidUserModelInput),
        };
        if source.scope() != &ModelScope::Project(project) {
            return Err(crate::RuntimeError::InvalidUserModelInput);
        }
        if source.status() != SourceStatus::Active || !source.permissions().learn() {
            return Err(crate::RuntimeError::Store(
                hull_store::StoreError::ControlBlocked,
            ));
        }
        let snapshot = self.user_model_snapshot(model, scope.clone()).await?;
        if snapshot.state_revision != expected_state {
            return Err(crate::RuntimeError::Store(
                hull_store::StoreError::RevisionConflict,
            ));
        }
        let page = self
            .store_call(move |store| store.events_after(project, after, limit))
            .await?;
        let mut state = expected_state;
        let mut recorded = 0usize;
        let mut examined = 0usize;
        let mut next_cursor = after;
        for envelope in page.events {
            examined += 1;
            next_cursor = envelope.cursor;
            let Some(episode) = observed_choice_episode(envelope, &source, &scope)? else {
                continue;
            };
            self.store_call({
                let scope = scope.clone();
                let source = source.clone();
                move |store| {
                    store.record_evidence(RecordEvidenceInput {
                        command_id,
                        actor: Actor::User,
                        fence: None,
                        model,
                        scope,
                        expected_state: state,
                        source,
                        episode,
                    })
                }
            })
            .await?;
            recorded += 1;
            state = self
                .user_model_snapshot(model, scope.clone())
                .await?
                .state_revision;
            break;
        }
        if recorded == 0 {
            next_cursor = page.next_cursor;
        }
        Ok(BehaviorIngestionProgress {
            examined,
            recorded,
            next_cursor,
            state_revision: state,
        })
    }

    /// Reads the current persisted model state for one explicitly selected scope.
    ///
    /// # Errors
    /// Returns a Store error or `ShuttingDown` if the Runtime is unavailable.
    pub async fn user_model_snapshot(
        &self,
        model: UserModelId,
        scope: ModelScope,
    ) -> Result<UserModelSnapshot, crate::RuntimeError> {
        self.store_call(move |store| store.user_model_snapshot(model, scope))
            .await
    }

    /// Reads a bounded evidence page, continuing only within its pinned high-water boundary.
    ///
    /// # Errors
    /// Returns a Store error for an invalid cursor or page bound, or `ShuttingDown` if unavailable.
    pub async fn user_model_evidence_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<EvidencePageCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<EvidenceEpisodePage, crate::RuntimeError> {
        self.store_call(move |store| store.evidence_page(model, scope, cursor, limit, max_bytes))
            .await
    }

    /// Reads only the requested evidence identities through the Store's model-scoped identity index.
    ///
    /// # Errors
    /// Returns a Store error for invalid IDs or a mismatched model scope, or `ShuttingDown` if unavailable.
    pub async fn user_model_evidence_by_ids(
        &self,
        model: UserModelId,
        scope: ModelScope,
        ids: Vec<EvidenceEpisodeId>,
    ) -> Result<Vec<EvidenceEpisode>, crate::RuntimeError> {
        self.store_call(move |store| store.evidence_by_ids(model, scope, ids))
            .await
    }

    /// Reads a bounded source page, continuing only within its pinned source-set boundary.
    ///
    /// # Errors
    /// Returns a Store error for an invalid cursor or page bound, or `ShuttingDown` if unavailable.
    pub async fn user_model_sources_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<ModelSourcePageCursor>,
        limit: usize,
    ) -> Result<ModelSourcePage, crate::RuntimeError> {
        self.store_call(move |store| store.model_sources_page(model, scope, cursor, limit))
            .await
    }

    /// Changes the user's explicit learn/use controls through the Store's CAS and receipt path.
    ///
    /// # Errors
    /// Returns a Store error when the state revision is stale or the Store rejects the mutation.
    pub async fn set_user_model_controls(
        &self,
        command_id: hull_core::CommandId,
        model: UserModelId,
        scope: ModelScope,
        expected_state: hull_core::ModelStateRevision,
        controls: LearningControls,
    ) -> Result<hull_store::CommitReceipt, crate::RuntimeError> {
        self.store_call(move |store| {
            store.set_learning_controls(SetLearningControlsInput {
                command_id,
                actor: hull_core::Actor::User,
                model,
                scope,
                expected_state,
                controls,
            })
        })
        .await
    }

    /// Forgets one source and immediately removes its evidence and dependent model revisions.
    ///
    /// The Store checks the expected state and commits source removal and content purge together.
    /// The external source file is never modified.
    ///
    /// # Errors
    /// Returns a Store error for stale state, missing source, or rejected removal, or `ShuttingDown`
    /// if the Runtime is unavailable.
    pub async fn remove_user_model_source(
        &self,
        input: RemoveModelSourceInput,
    ) -> Result<hull_store::CommitReceipt, crate::RuntimeError> {
        self.store_call(move |store| store.remove_model_source(input))
            .await
    }
}

const USER_MODEL_ID_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x9b6d_9d70_a5dd_4e48_8b11_9da5_ba12_0641);

fn default_user_model_id(scope: &ModelScope) -> UserModelId {
    let name = match scope {
        ModelScope::OwnerGlobal => "hull-user-model/v1/owner-global".to_owned(),
        ModelScope::Project(project) => format!("hull-user-model/v1/project/{project}"),
    };
    UserModelId::from_uuid(uuid::Uuid::new_v5(
        &USER_MODEL_ID_NAMESPACE,
        name.as_bytes(),
    ))
}

#[allow(clippy::too_many_lines)]
fn build_import_adoption_sources(
    scope: &ModelScope,
    paths: &[PathBuf],
    preview: &ImportPreview,
    selections: Vec<ImportAdoptionSelection>,
) -> Result<Vec<ImportedEvidenceSource>, crate::RuntimeError> {
    const MAX_BATCH_BYTES: usize = 10 * 1024 * 1024;
    if paths.len() != preview.sources().len()
        || selections.is_empty()
        || selections.len() > import::MAX_IMPORT_FILES
    {
        return Err(crate::RuntimeError::InvalidUserModelInput);
    }
    let mut selected_indexes = BTreeSet::new();
    let mut total_bytes = 0usize;
    let mut batches = Vec::with_capacity(selections.len());
    let recorded_at = preview.previewed_at();
    for selection in selections {
        if !selected_indexes.insert(selection.selection_index)
            || selection.candidate_ids.is_empty()
            || !selection.permissions.learn()
        {
            return Err(crate::RuntimeError::InvalidUserModelInput);
        }
        let source_preview = preview
            .sources()
            .get(selection.selection_index)
            .ok_or(crate::RuntimeError::InvalidUserModelInput)?;
        if source_preview.error().is_some()
            || source_preview.decision_schema() != Some(1)
            || source_preview.parser_version() != Some(import::DECISION_PARSER_VERSION)
        {
            return Err(crate::RuntimeError::UserModelImport(
                ImportParseError::NotAdoptable,
            ));
        }
        let bytes = read_selected_file(&paths[selection.selection_index])
            .map_err(crate::RuntimeError::UserModelImport)?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_BATCH_BYTES {
            return Err(crate::RuntimeError::UserModelImport(
                ImportParseError::TooManyFiles,
            ));
        }
        let actual_hash = ContentHash::sha256(&bytes);
        if source_preview.content_hash() != Some(&actual_hash) {
            return Err(crate::RuntimeError::UserModelImport(
                ImportParseError::ChangedSincePreview,
            ));
        }
        let file_name = paths[selection.selection_index]
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let candidates =
            parse_import_bytes(file_name, &bytes).map_err(crate::RuntimeError::UserModelImport)?;
        if candidates != source_preview.candidates() {
            return Err(crate::RuntimeError::UserModelImport(
                ImportParseError::ChangedSincePreview,
            ));
        }
        let mut candidate_ids = BTreeSet::new();
        let mut selected = Vec::with_capacity(selection.candidate_ids.len());
        for candidate_id in &selection.candidate_ids {
            if !candidate_ids.insert(candidate_id.as_str()) {
                return Err(crate::RuntimeError::InvalidUserModelInput);
            }
            let candidate = candidates
                .iter()
                .find(|candidate| candidate.id() == candidate_id)
                .ok_or(crate::RuntimeError::InvalidUserModelInput)?;
            let answer = candidate.selection_or_correction().ok_or_else(|| {
                crate::RuntimeError::UserModelImport(ImportParseError::NotAdoptable)
            })?;
            selected.push((candidate, answer));
        }
        let parser_version = import::DECISION_PARSER_VERSION.to_owned();
        let source_id = stable_import_id(scope, &actual_hash, &parser_version)?;
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new(format!("imports/{source_id}"))
                .map_err(|_| crate::RuntimeError::InvalidUserModelInput)?,
            actual_hash,
        );
        let source = ModelSource::new(
            source_id,
            scope.clone(),
            source_revision.clone(),
            parser_version,
            selection.permissions,
            SourceStatus::Active,
            recorded_at,
        )
        .map_err(|_| crate::RuntimeError::InvalidUserModelInput)?;
        let episodes = selected
            .into_iter()
            .map(|(candidate, answer)| {
                let mut identity = source_id.to_string();
                identity.push(':');
                identity.push_str(candidate.id());
                let episode_id = deterministic_episode_id(&identity)?;
                EvidenceEpisode::new_imported_attributed(EvidenceEpisodeInput {
                    id: episode_id,
                    source: source_id,
                    source_revision: source_revision.clone(),
                    origin_event: None,
                    dedup_key: candidate.id().to_owned(),
                    scope: scope.clone(),
                    actor: Actor::System,
                    trust: EvidenceTrust::ImportedAttributed,
                    situation: candidate.situation().to_owned(),
                    options: candidate.options().to_vec(),
                    selection_or_correction: answer.to_owned(),
                    rationale: candidate.rationale().map(str::to_owned),
                    supersedes: None,
                    occurred_at: None,
                    recorded_at,
                })
                .map_err(|_| crate::RuntimeError::InvalidUserModelInput)
            })
            .collect::<Result<Vec<_>, _>>()?;
        batches.push(ImportedEvidenceSource { source, episodes });
    }
    Ok(batches)
}

fn stable_import_id(
    scope: &ModelScope,
    content_hash: &ContentHash,
    parser_version: &str,
) -> Result<ModelSourceId, crate::RuntimeError> {
    let scope =
        serde_json::to_vec(scope).map_err(|_| crate::RuntimeError::InvalidUserModelInput)?;
    let mut identity = scope;
    identity.extend_from_slice(content_hash.as_str().as_bytes());
    identity.extend_from_slice(parser_version.as_bytes());
    let hash = ContentHash::sha256(&identity);
    let uuid = uuid::Uuid::parse_str(&format!(
        "{}-{}-{}-{}-{}",
        &hash.as_str()[..8],
        &hash.as_str()[8..12],
        &hash.as_str()[12..16],
        &hash.as_str()[16..20],
        &hash.as_str()[20..32]
    ))
    .map_err(|_| crate::RuntimeError::InvalidUserModelInput)?;
    Ok(ModelSourceId::from_uuid(uuid))
}

fn deterministic_episode_id(identity: &str) -> Result<EvidenceEpisodeId, crate::RuntimeError> {
    let hash = ContentHash::sha256(identity.as_bytes());
    let uuid = uuid::Uuid::parse_str(&format!(
        "{}-{}-{}-{}-{}",
        &hash.as_str()[..8],
        &hash.as_str()[8..12],
        &hash.as_str()[12..16],
        &hash.as_str()[16..20],
        &hash.as_str()[20..32]
    ))
    .map_err(|_| crate::RuntimeError::InvalidUserModelInput)?;
    Ok(EvidenceEpisodeId::from_uuid(uuid))
}

fn observed_choice_episode(
    envelope: hull_core::EventEnvelope,
    source: &ModelSource,
    scope: &ModelScope,
) -> Result<Option<EvidenceEpisode>, crate::RuntimeError> {
    let hull_core::DomainEvent::DecisionAnswered { snapshot, answer } = envelope.event else {
        return Ok(None);
    };
    if envelope.actor != Actor::User
        || answer.actor != Actor::User
        || answer.origin != hull_core::AnswerOrigin::Manual
    {
        return Ok(None);
    }
    let DecisionResponsePayload::Choose {
        value: DecisionValue::Text(selection),
    } = answer.payload
    else {
        return Ok(None);
    };
    let request = snapshot.request;
    let options = request
        .response_options
        .into_iter()
        .filter(|option| option.response == hull_core::DecisionResponseKind::Choose)
        .map(|option| option.label)
        .collect();
    let episode = EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::from_uuid(envelope.id.as_uuid()),
        source: source.id(),
        source_revision: source.revision().clone(),
        origin_event: Some(envelope.id),
        dedup_key: envelope.id.to_string(),
        scope: scope.clone(),
        actor: Actor::User,
        trust: EvidenceTrust::ObservedUserChoice,
        situation: request.question,
        options,
        selection_or_correction: selection,
        rationale: answer.note,
        supersedes: None,
        occurred_at: Some(envelope.occurred_at),
        recorded_at: envelope.occurred_at,
    })
    .map_err(|_| crate::RuntimeError::InvalidUserModelInput)?;
    Ok(Some(episode))
}

/// Progress for one bounded journal-ingestion page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BehaviorIngestionProgress {
    /// Journal events examined, including unrelated events.
    pub examined: usize,
    /// New or deduplicated manual choices processed as evidence.
    pub recorded: usize,
    /// Cursor to use for the next page.
    pub next_cursor: EventCursor,
    /// Current model state revision after successful processing.
    pub state_revision: hull_core::ModelStateRevision,
}
