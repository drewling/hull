use super::{
    Actor, AnswerDecisionInput, ArtifactRef, CommandId, ProjectId, Runtime, RuntimeError,
    StoreError, TaskId, workflows,
};
use hull_core::SeatId;
use std::{fs, path::PathBuf};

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
        .await?;
        Ok(())
    }

    /// Creates a project task and its initial obligation.
    ///
    /// # Errors
    /// Returns an error if the task cannot be saved.
    pub async fn create_task(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        owner: SeatId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.create_task(command_id, project, task, &title, owner)
        })
        .await?;
        Ok(())
    }

    /// Atomically creates a task and pins its validated execution input.
    ///
    /// # Errors
    /// Returns an error if the input or task cannot be saved.
    pub async fn create_task_with_input(
        &self,
        command_id: CommandId,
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
                command_id,
                project,
                task,
                title,
                owner,
                input,
            })
        })
        .await?;
        Ok(())
    }

    /// Pins a validated execution input to a work item.
    ///
    /// # Errors
    /// Returns an error if the actor, input, or work revision is invalid.
    pub async fn set_work_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        input: ArtifactRef,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if actor != Actor::User {
            return Err(RuntimeError::Store(StoreError::WorkNotAuthorized));
        }
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        self.store_change(Some(project), None, move |store| {
            store.set_work_execution_input(project, task, actor, expected_revision, &input)
        })
        .await?;
        Ok(())
    }

    /// Creates a project rooted at an existing directory.
    ///
    /// Returns whether the project was created or the canonical root already existed.
    ///
    /// # Errors
    /// Returns an error if the root is invalid or the project cannot be saved.
    pub async fn create_project(
        &self,
        command_id: CommandId,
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
            let outcome = store.create_project(command_id, project, &name, root.path())?;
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
        self.store_change(None, None, move |store| {
            store.rename_project(project, &name)
        })
        .await?;
        Ok(())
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
        .await?;
        Ok(())
    }

    /// Adds a seat to a project.
    ///
    /// # Errors
    /// Returns an error if the seat cannot be saved.
    pub async fn create_seat(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: String,
        role: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let initial_model = self.initial_seat_model()?;
        self.store_change(Some(project), None, move |store| {
            store.create_seat_configured(hull_core::CreateSeatInput {
                command_id,
                project,
                seat,
                name,
                role,
                actor: hull_core::Actor::User,
                initial_model,
            })
        })
        .await?;
        Ok(())
    }
}
