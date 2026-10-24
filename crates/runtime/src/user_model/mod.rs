mod import;
mod matcher;
mod rewrite;

use hull_core::{
    Actor, DecisionResponsePayload, DecisionValue, EventCursor, EvidenceEpisode, EvidenceEpisodeId,
    EvidenceEpisodeInput, EvidenceTrust, LearningControls, ModelScope, ModelSource, SourceStatus,
    UserModelId,
};
use hull_store::{
    EvidenceEpisodePage, EvidencePageCursor, ModelSourcePage, ModelSourcePageCursor,
    RecordEvidenceInput, SetLearningControlsInput, UserModelSnapshot,
};
use std::path::PathBuf;

pub use import::{
    ImportCandidate, ImportCandidateState, ImportParseError, ImportPreview, ImportSourcePreview,
    parse_import_bytes, preview_selected_files, read_selected_file,
};
pub use matcher::{
    BehaviorPair, ConversationMessage, MessageRole, extract_behavior_pairs, is_decision_proposal,
};
pub use rewrite::{RewriteUserModelInput, RewriteUserModelOutcome};

impl crate::Runtime {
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
