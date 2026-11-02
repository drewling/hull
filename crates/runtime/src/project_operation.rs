use crate::{Runtime, RuntimeError};
use hull_core::ProjectId;
use hull_store::{ProjectOperationPermit, ProjectOperationRef, ProjectWorkerPermit};
use std::sync::{Arc, Mutex};

/// Shared owner for one admitted project operation. Clones retain a non-owning call reference;
/// only `complete_generation` or `complete_without_generation` consumes the root permit.
#[derive(Clone)]
pub(super) struct ProjectOperationOwner {
    permit: Arc<Mutex<Option<ProjectOperationPermit>>>,
    reference: ProjectOperationRef,
    project: ProjectId,
}

impl Runtime {
    pub(super) async fn begin_project_operation(
        &self,
        project: ProjectId,
    ) -> Result<ProjectOperationOwner, RuntimeError> {
        let permit = self
            .store_call(move |store| store.begin_project_operation(project))
            .await?;
        Ok(ProjectOperationOwner::new(permit, project))
    }
}

impl ProjectOperationOwner {
    pub(super) fn new(permit: ProjectOperationPermit, project: ProjectId) -> Self {
        let reference = permit.as_ref();
        Self {
            permit: Arc::new(Mutex::new(Some(permit))),
            reference,
            project,
        }
    }

    pub(super) fn reference(&self) -> ProjectOperationRef {
        self.reference.clone()
    }

    pub(super) fn fork_worker(&self) -> Result<ProjectWorkerPermit, RuntimeError> {
        let guard = self
            .permit
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        guard
            .as_ref()
            .ok_or(RuntimeError::StoreWorkerFailed)?
            .fork_worker()
            .map_err(RuntimeError::Store)
    }

    pub(super) const fn project(&self) -> ProjectId {
        self.project
    }

    pub(super) fn bind_generation(
        &self,
        run: hull_core::RunId,
        attempt: hull_core::AttemptId,
    ) -> Result<(), RuntimeError> {
        let guard = self
            .permit
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        guard
            .as_ref()
            .ok_or(RuntimeError::StoreWorkerFailed)?
            .bind_generation(run, attempt)
            .map_err(RuntimeError::Store)
    }

    pub(super) async fn complete_generation(&self, runtime: &Runtime) -> Result<(), RuntimeError> {
        let permit = self
            .permit
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take()
            .ok_or(RuntimeError::StoreWorkerFailed)?;
        runtime
            .store_call(move |store| permit.complete_generation(&store))
            .await
    }

    pub(super) async fn complete_without_generation(
        &self,
        runtime: &Runtime,
    ) -> Result<(), RuntimeError> {
        let permit = self
            .permit
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take()
            .ok_or(RuntimeError::StoreWorkerFailed)?;
        runtime
            .store_call(move |store| permit.complete_without_generation(&store))
            .await
    }

    pub(super) async fn complete_rejected_run_admission(
        &self,
        runtime: &Runtime,
        run: hull_core::RunId,
        attempt: hull_core::AttemptId,
    ) -> Result<(), RuntimeError> {
        let permit = self
            .permit
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take()
            .ok_or(RuntimeError::StoreWorkerFailed)?;
        runtime
            .store_call(move |store| permit.complete_rejected_run_admission(&store, run, attempt))
            .await
    }
}
