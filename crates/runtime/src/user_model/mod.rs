mod import;
mod matcher;

use hull_core::{LearningControls, ModelScope, UserModelId};
use hull_store::{
    EvidenceEpisodePage, EvidencePageCursor, ModelSourcePage, ModelSourcePageCursor,
    SetLearningControlsInput, UserModelSnapshot,
};

pub use import::{
    ImportCandidate, ImportCandidateState, ImportParseError, ImportPreview, ImportSourcePreview,
    parse_import_bytes, preview_selected_files, read_selected_file,
};
pub use matcher::{
    BehaviorPair, ConversationMessage, MessageRole, extract_behavior_pairs, is_decision_proposal,
};

impl crate::Runtime {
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
