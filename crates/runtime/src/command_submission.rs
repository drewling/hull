use super::{
    AnswerDecisionInput, ArtifactRef, ProjectId, Runtime, RuntimeError, TaskId, workflows,
};
use crate::runtime_error::RuntimeStoreFailure;
use crate::team_definition_file::ProjectTeamDefinitionWritePolicy;
use hull_core::SeatId;
use std::{fs, path::PathBuf};

/// Result of applying a project lifecycle change to the displayed state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchiveProjectOutcome {
    Applied,
    Stale,
}

impl Runtime {
    /// Atomically records a decision answer and its eligible profile evidence.
    ///
    /// # Errors
    /// Returns the authoritative answer error or an error if Runtime is shutting down.
    pub async fn answer_decision(&self, input: AnswerDecisionInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let decision = input.answer.decision;
        self.store_change(None, Some(decision), move |store| {
            store.answer_decision(input)
        })
        .await
    }

    /// Records an explicit human correction to an already-automatic answer.
    ///
    /// # Errors
    /// Rejects stale profile revisions, unauthorized or non-automatic decisions, and Store errors.
    pub async fn record_user_correction(
        &self,
        context: &crate::DecisionReadContext,
        project: Option<hull_core::ProjectId>,
        correction: hull_core::user_profile::UserCorrection,
    ) -> Result<hull_core::user_profile::UserCorrectionOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        let include_host = context.include_host;
        let decision = correction.decision;
        let changes = self.inner.changes.clone();
        let scheduler = self.inner.routine_scheduler_changed.clone();
        self.store_call(move |store| {
            let scope = hull_store::DecisionReadScope::new(&projects, include_host, project);
            let outcome = store.record_user_correction(scope, &correction)?;
            if outcome == hull_core::user_profile::UserCorrectionOutcome::Recorded {
                drop(changes.send(crate::RuntimeChange::Data {
                    project,
                    decision: Some(decision),
                }));
                scheduler.notify_one();
            }
            Ok(outcome)
        })
        .await
    }

    /// Creates a project task and its initial obligation.
    ///
    /// # Errors
    /// Returns an error if the task cannot be saved.
    pub async fn create_task(
        &self,
        project: ProjectId,
        task: TaskId,
        title: String,
        owner: SeatId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.create_task(project, task, &title, owner)
        })
        .await
    }

    /// Atomically creates a task and pins its validated execution input.
    ///
    /// # Errors
    /// Returns an error if the input or task cannot be saved.
    pub async fn create_task_with_input(
        &self,
        project: ProjectId,
        task: TaskId,
        title: String,
        owner: SeatId,
        input: ArtifactRef,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        self.store_change(Some(project), None, move |store| {
            store.create_task_with_input(hull_store::CreateTaskWithInput {
                project,
                task,
                title,
                owner,
                input,
            })
        })
        .await
    }

    /// Pins a validated execution input to a work item.
    ///
    /// # Errors
    /// Returns an error if the input, project, or work revision is invalid.
    pub async fn set_work_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
        expected_revision: u64,
        input: ArtifactRef,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        self.store_change(Some(project), None, move |store| {
            store.set_work_execution_input(project, task, expected_revision, &input)
        })
        .await
    }

    /// Reuses a saved workspace project, or creates one for the supplied root.
    ///
    /// # Errors
    /// Returns an error if the saved project cannot be read or a new project cannot be created.
    pub async fn ensure_workspace_project(
        &self,
        project: ProjectId,
        name: &str,
        root: PathBuf,
    ) -> Result<ProjectId, RuntimeError> {
        match self.project_roster(project, 1).await {
            Ok(_) => Ok(project),
            Err(RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Project(
                hull_store::ProjectErrorKind::NotFound,
            )))) => match self.create_project(project, name.to_owned(), root).await? {
                hull_core::ProjectCreationOutcome::Created(project)
                | hull_core::ProjectCreationOutcome::AlreadyExists(project) => Ok(project),
            },
            Err(error) => Err(error),
        }
    }

    /// Creates a project rooted at an existing directory.
    ///
    /// Returns whether the project was created or the canonical root already existed.
    ///
    /// # Errors
    /// Returns an error if the root is invalid or the project cannot be saved.
    pub async fn create_project(
        &self,
        project: ProjectId,
        name: String,
        root: PathBuf,
    ) -> Result<hull_core::ProjectCreationOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let root = self
            .blocking_call(move || {
                let canonical =
                    fs::canonicalize(root).map_err(|_| RuntimeError::InvalidProjectRoot)?;
                if !canonical.is_dir() || canonical.to_str().is_none() {
                    return Err(RuntimeError::InvalidProjectRoot);
                }
                let bound =
                    std::sync::Arc::new(crate::project_root::BoundProjectRoot::open(canonical)?);
                Ok(bound)
            })
            .await?;
        let inner = self.inner.clone();
        self.store_call(move |store| {
            let outcome = store.create_project(project, &name, root.path())?;
            let bound_project = match outcome {
                hull_core::ProjectCreationOutcome::Created(id)
                | hull_core::ProjectCreationOutcome::AlreadyExists(id) => id,
            };
            inner
                .project_roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(bound_project)
                .or_insert(Some(root));
            if matches!(outcome, hull_core::ProjectCreationOutcome::Created(_)) {
                drop(inner.changes.send(crate::RuntimeChange::Data {
                    project: None,
                    decision: None,
                }));
                inner.routine_scheduler_changed.notify_one();
            }
            Ok(outcome)
        })
        .await
    }

    /// Renames a project.
    ///
    /// # Errors
    /// Returns an error if the project cannot be updated.
    pub async fn rename_project(
        &self,
        project: ProjectId,
        name: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change_with_team_definition(
            project,
            None,
            None,
            ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
            move |store| store.rename_project(project, &name),
        )
        .await
    }

    /// Changes a project's archived state.
    ///
    /// # Errors
    /// Returns an error if the project cannot be updated.
    pub async fn archive_project(
        &self,
        project: ProjectId,
        archived: bool,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(None, None, move |store| {
            store.set_project_archived(project, archived)
        })
        .await
    }

    /// Changes a project's archived state only if it still matches the observed value.
    ///
    /// An active-to-archived-to-active transition is not distinguished when `expected` is None.
    ///
    /// # Errors
    /// Returns an error if the Store cannot apply the change.
    pub async fn archive_project_if(
        &self,
        project: ProjectId,
        expected: Option<hull_core::Timestamp>,
        archived: bool,
    ) -> Result<ArchiveProjectOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let changes = self.inner.changes.clone();
        let scheduler = self.inner.routine_scheduler_changed.clone();
        self.store_call(move |store| {
            let applied = match store.set_project_archived_if(project, expected, archived) {
                Ok(applied) => applied,
                Err(hull_store::StoreError::Project(hull_store::ProjectErrorKind::NotFound)) => {
                    false
                }
                Err(error) => return Err(error),
            };
            if applied {
                drop(changes.send(crate::RuntimeChange::Data {
                    project: None,
                    decision: None,
                }));
                scheduler.notify_one();
            }
            Ok(if applied {
                ArchiveProjectOutcome::Applied
            } else {
                ArchiveProjectOutcome::Stale
            })
        })
        .await
    }

    /// Adds a seat to a project.
    ///
    /// # Errors
    /// Returns an error if the seat cannot be saved.
    pub async fn create_seat(
        &self,
        project: ProjectId,
        seat: SeatId,
        name: String,
        role: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| {
                store.create_seat_configured(hull_core::CreateSeatInput {
                    project,
                    seat,
                    name,
                    role,
                    icon: None,
                    role_prompt: None,
                    actor: hull_core::Actor::User,
                    initial_model: None,
                })
            },
        )
        .await
    }
}
