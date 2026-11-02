//! Runtime-backed user-model reads and owner mutations for the inspection screen.

use super::{ProjectLoadError, ProjectSelection, ReadAdmission, RuntimeProjectData};
use hull_core::{
    AttemptId, CommandId, LearningControls, ModelScope, ModelSourceId, QueueItemId, RunId, SeatId,
    SourceStatus, TaskId, Timestamp, UserModelId, UserModelRevisionId,
};
use hull_runtime::{
    CommitReceipt, CorrectUserModelEvidenceInput, EvidencePageCursor, ModelSourcePage,
    RemoveModelSourceInput, UserModelSnapshot,
};
use hull_runtime::{
    EnsureNativeSeatForStart, EvidenceEpisodePage, ImportAdoptionSelection, ImportPreview,
    RewriteUserModelInput, RewriteUserModelOutcome, RuntimeCommand, RuntimeError,
};
use std::path::PathBuf;

const USER_MODEL_EVIDENCE_PAGE_LIMIT: usize = 100;
const USER_MODEL_EVIDENCE_PAGE_MAX_BYTES: usize = 256 * 1024;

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

pub(crate) struct UserModelUpdateOutcome {
    pub task: Option<TaskId>,
    pub result: Result<RewriteUserModelOutcome, String>,
}

pub(crate) struct UserModelImportRequest {
    pub command_id: CommandId,
    pub model: UserModelId,
    pub scope: ModelScope,
    pub expected_state: hull_core::ModelStateRevision,
    pub paths: Vec<PathBuf>,
    pub preview: ImportPreview,
    pub selections: Vec<ImportAdoptionSelection>,
}

struct UserModelUpdateRequest {
    project: hull_core::ProjectId,
    model: UserModelId,
    scope: ModelScope,
    expected_state: hull_core::ModelStateRevision,
    route: super::ResolvedStartRoute,
}

impl RuntimeProjectData {
    pub async fn update_user_model(
        &self,
        model: UserModelId,
        scope: ModelScope,
        expected_state: hull_core::ModelStateRevision,
    ) -> UserModelUpdateOutcome {
        if !matches!(&scope, ModelScope::Project(project) if *project == self.project) {
            return UserModelUpdateOutcome {
                task: None,
                result: Err("Rebuilding is available for this project only.".to_owned()),
            };
        }
        let route = match self.resolve_start_route() {
            Ok(route) => route,
            Err(reason) => {
                return UserModelUpdateOutcome {
                    task: None,
                    result: Err(reason),
                };
            }
        };
        let Some(guard) = self.tracker.begin_operation() else {
            return UserModelUpdateOutcome {
                task: None,
                result: Err("Hull is closing. Reopen the project to retry.".to_owned()),
            };
        };
        let runtime = self.runtime.clone();
        let executor = self.executor.clone();
        let request = UserModelUpdateRequest {
            project: self.project,
            model,
            scope,
            expected_state,
            route,
        };
        let result = executor
            .spawn(async move {
                let _guard = guard;
                Box::pin(execute_user_model_update(runtime, request)).await
            })
            .await
            .map_err(|_| "The Runtime stopped before the model update finished.".to_owned())
            .unwrap_or((
                None,
                Err("The Runtime stopped before the model update finished.".to_owned()),
            ));
        UserModelUpdateOutcome {
            task: result.0,
            result: result.1,
        }
    }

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
                                USER_MODEL_EVIDENCE_PAGE_LIMIT,
                                USER_MODEL_EVIDENCE_PAGE_MAX_BYTES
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
                        .map_err(super::map_join_error)
                        .and_then(|result| result.map_err(ProjectLoadError::from))
                }
                ReadAdmission::Busy => Err(ProjectLoadError::Busy),
                ReadAdmission::Closed => Err(ProjectLoadError::ExecutorStopped),
            }
        } else {
            Err(ProjectLoadError::from(RuntimeError::InvalidUserModelInput))
        };
        UserModelLoadOutcome { selection, result }
    }

    pub async fn load_user_model_evidence_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: EvidencePageCursor,
    ) -> Result<EvidenceEpisodePage, ProjectLoadError> {
        if !scope_matches(&scope, self.project) || cursor.model != model || cursor.scope != scope {
            return Err(ProjectLoadError::from(RuntimeError::InvalidUserModelInput));
        }
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .user_model_evidence_page(
                        model,
                        scope,
                        Some(cursor),
                        USER_MODEL_EVIDENCE_PAGE_LIMIT,
                        USER_MODEL_EVIDENCE_PAGE_MAX_BYTES,
                    )
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn preview_user_model_import(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<ImportPreview, RuntimeError> {
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.preview_user_model_import(paths).await })
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub async fn adopt_user_model_import(
        &self,
        request: UserModelImportRequest,
    ) -> UserModelCommandOutcome {
        let UserModelImportRequest {
            command_id,
            model,
            scope,
            expected_state,
            paths,
            preview,
            selections,
        } = request;
        let result = if scope_matches(&scope, self.project) {
            let runtime = self.runtime.clone();
            self.executor
                .spawn(async move {
                    runtime
                        .adopt_user_model_import(
                            command_id,
                            model,
                            scope,
                            expected_state,
                            paths,
                            preview,
                            selections,
                        )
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

async fn execute_user_model_update(
    runtime: hull_runtime::Runtime,
    request: UserModelUpdateRequest,
) -> (Option<TaskId>, Result<RewriteUserModelOutcome, String>) {
    let sources = match eligible_update_sources(&runtime, &request).await {
        Ok(sources) => sources,
        Err(error) => return (None, Err(error)),
    };
    let seat = match runtime
        .ensure_native_seat_for_start(EnsureNativeSeatForStart {
            request_id: CommandId::new(),
            project: request.project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await
    {
        Ok(seat) => seat.seat,
        Err(_) => {
            return (
                None,
                Err("A seat could not be prepared for the update. Check that the project is available, then try Update now again.".into()),
            );
        }
    };
    let task = TaskId::new();
    if runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project: request.project,
            task,
            title: "Rebuild the user model".to_owned(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .is_err()
    {
        return (None, Err("The rebuild task could not be saved.".into()));
    }
    let result = runtime
        .rewrite_user_model(RewriteUserModelInput {
            command_id: CommandId::new(),
            commit_command_id: CommandId::new(),
            revision_id: UserModelRevisionId::new(),
            committed_at: Timestamp::now(),
            model: request.model,
            scope: ModelScope::Project(request.project),
            expected_state: request.expected_state,
            sources,
            task,
            run: RunId::new(),
            attempt: AttemptId::new(),
            owner: seat,
            route: request.route.route,
            route_source: request.route.route_source,
        })
        .await
        .map_err(|_| "The user model could not be rebuilt. Refresh and retry.".to_owned());
    (Some(task), result)
}

async fn eligible_update_sources(
    runtime: &hull_runtime::Runtime,
    request: &UserModelUpdateRequest,
) -> Result<Vec<ModelSourceId>, String> {
    let snapshot = runtime
        .user_model_snapshot(request.model, request.scope.clone())
        .await
        .map_err(|_| "Hull could not read the current model.".to_owned())?;
    if snapshot.state_revision != request.expected_state
        || !snapshot.controls.learn_enabled()
        || !snapshot.controls.use_enabled()
    {
        return Err("The model changed or learning is off. Refresh and try again.".to_owned());
    }
    let sources = runtime
        .user_model_sources_page(request.model, request.scope.clone(), None, 100)
        .await
        .map_err(|_| "Hull could not read the model sources.".to_owned())?;
    if sources.next.is_some() {
        return Err("There are too many sources to rebuild in one update.".to_owned());
    }
    let selected: Vec<_> = sources
        .sources
        .into_iter()
        .filter(|source| {
            source.status() == SourceStatus::Active
                && source.permissions().learn()
                && source.permissions().use_for_model()
        })
        .map(|source| source.id())
        .collect();
    if selected.is_empty() {
        return Err("No active sources are available to rebuild the model.".to_owned());
    }
    Ok(selected)
}

fn scope_matches(scope: &ModelScope, project: hull_core::ProjectId) -> bool {
    match scope {
        ModelScope::Project(selected) => *selected == project,
        ModelScope::OwnerGlobal => true,
    }
}
