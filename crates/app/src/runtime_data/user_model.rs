//! Runtime-backed user-model reads and owner mutations for the inspection screen.

use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{CommandId, LearningControls, ModelScope, ModelSourceId, UserModelId};
use hull_runtime::{EvidenceEpisodePage, RuntimeError};
use hull_store::{
    CommitReceipt, CorrectUserModelEvidenceInput, ModelSourcePage, RemoveModelSourceInput,
    UserModelSnapshot,
};

pub(crate) struct UserModelLoadOutcome {
    pub selection: ProjectSelection,
    pub result: Result<UserModelBundle, ProjectLoadError>,
}

pub(crate) struct UserModelBundle {
    pub snapshot: UserModelSnapshot,
    pub evidence: EvidenceEpisodePage,
    pub sources: ModelSourcePage,
}

pub(crate) struct UserModelCommandOutcome {
    pub result: Result<CommitReceipt, RuntimeError>,
}

impl RuntimeProjectData {
    pub async fn load_user_model(
        &self,
        selection: ProjectSelection,
        scope: ModelScope,
    ) -> UserModelLoadOutcome {
        let selected_scope = scope.clone();
        let result = if scope_matches(&scope, self.project) {
            match self.tracker.begin() {
                ReadAdmission::Acquired(guard) => {
                    let runtime = self.runtime.clone();
                    let task = self.executor.spawn(async move {
                        let _guard = guard;
                        let snapshot = runtime
                            .get_or_create_default_user_model(selected_scope.clone())
                            .await?;
                        let model = snapshot.model;
                        let (evidence, sources) = tokio::try_join!(
                            runtime.user_model_evidence_page(
                                model,
                                selected_scope.clone(),
                                None,
                                100,
                                256 * 1024
                            ),
                            runtime.user_model_sources_page(
                                model,
                                selected_scope.clone(),
                                None,
                                100
                            ),
                        )?;
                        Ok::<_, RuntimeError>(UserModelBundle {
                            snapshot,
                            evidence,
                            sources,
                        })
                    });
                    task.await
                        .map_err(|_| ProjectLoadError::ExecutorStopped)
                        .and_then(|result| result.map_err(|_| ProjectLoadError::Runtime))
                }
                ReadAdmission::Busy => Err(ProjectLoadError::Busy),
                ReadAdmission::Closed => Err(ProjectLoadError::ExecutorStopped),
            }
        } else {
            Err(ProjectLoadError::Runtime)
        };
        UserModelLoadOutcome { selection, result }
    }

    pub async fn set_user_model_controls(
        &self,
        model: UserModelId,
        scope: ModelScope,
        expected_state: hull_core::ModelStateRevision,
        controls: LearningControls,
    ) -> UserModelCommandOutcome {
        let command_id = CommandId::new();
        let result = if scope_matches(&scope, self.project) {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move {
                    runtime
                        .set_user_model_controls(command_id, model, scope, expected_state, controls)
                        .await
                })
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)
                .and_then(|result| result)
        } else {
            Err(RuntimeError::InvalidUserModelInput)
        };
        UserModelCommandOutcome { result }
    }

    pub async fn correct_user_model(
        &self,
        input: CorrectUserModelEvidenceInput,
    ) -> UserModelCommandOutcome {
        let result = if scope_matches(&input.scope, self.project) {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move { runtime.correct_user_model(input).await })
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)
                .and_then(|result| result)
        } else {
            Err(RuntimeError::InvalidUserModelInput)
        };
        UserModelCommandOutcome { result }
    }

    pub async fn forget_user_model_source(
        &self,
        model: UserModelId,
        scope: ModelScope,
        expected_state: hull_core::ModelStateRevision,
        source: ModelSourceId,
    ) -> UserModelCommandOutcome {
        let command_id = CommandId::new();
        let result = if scope_matches(&scope, self.project) {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move {
                    runtime
                        .remove_user_model_source(RemoveModelSourceInput {
                            command_id,
                            actor: hull_core::Actor::User,
                            model,
                            scope,
                            expected_state,
                            source,
                        })
                        .await
                })
                .await
                .map_err(|_| RuntimeError::StoreWorkerFailed)
                .and_then(|result| result)
        } else {
            Err(RuntimeError::InvalidUserModelInput)
        };
        UserModelCommandOutcome { result }
    }
}

fn scope_matches(scope: &ModelScope, project: hull_core::ProjectId) -> bool {
    match scope {
        ModelScope::Project(selected) => *selected == project,
        ModelScope::OwnerGlobal => true,
    }
}
