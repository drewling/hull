use hull_core::{CommandId, ProjectId, RunId, RunState, SeatId};
use hull_core::{ProjectLeadDesignation, ProjectLeadState};
use hull_store::ProjectLeadProvision;

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// Reads persisted lead availability for a project without inferring it from seat metadata.
    ///
    /// # Errors
    ///
    /// Returns an error if the Store cannot read the project's designation.
    pub async fn project_lead_designation(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadDesignation, RuntimeError> {
        self.store_call(move |store| store.project_lead_designation(project))
            .await
    }

    /// Ensures a new dedicated lead exists for an uninitialized project.
    ///
    /// This is a host lifecycle operation, not a model command or tool. Revoked projects remain
    /// unavailable until the host explicitly invokes `restore_default_project_lead`.
    ///
    /// # Errors
    ///
    /// Returns an error if the project cannot be read or a new lead cannot be provisioned.
    pub async fn ensure_default_project_lead(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadProvision, RuntimeError> {
        let command = CommandId::new();
        let seat = SeatId::new();
        let inner = self.inner.clone();
        self.store_call(move |store| {
            let provision = store.ensure_project_lead(command, project, seat)?;
            if provision.receipt.is_some() {
                drop(inner.changes.send(crate::RuntimeChange::Data {
                    project: Some(project),
                    decision: None,
                }));
                inner.routine_scheduler_changed.notify_one();
            }
            Ok(provision)
        })
        .await
    }

    /// Restores a revoked project with a fresh dedicated lead seat.
    ///
    /// This host-only lifecycle operation is intentionally not part of tool
    /// registration.
    ///
    /// # Errors
    ///
    /// Returns an error if the project is not revoked or a new lead cannot be provisioned.
    pub async fn restore_default_project_lead(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadProvision, RuntimeError> {
        let command = CommandId::new();
        let seat = SeatId::new();
        let inner = self.inner.clone();
        self.store_call(move |store| {
            let provision = store.restore_project_lead(command, project, seat)?;
            if provision.receipt.is_some() {
                drop(inner.changes.send(crate::RuntimeChange::Data {
                    project: Some(project),
                    decision: None,
                }));
                inner.routine_scheduler_changed.notify_one();
            }
            Ok(provision)
        })
        .await
    }

    /// Transfers lead authority through a trusted host lifecycle path.
    ///
    /// # Errors
    ///
    /// Returns an error if the expected lead changed, the target is not a project member, or the
    /// Store cannot persist the transfer.
    pub async fn transfer_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
        next_lead: SeatId,
    ) -> Result<(), RuntimeError> {
        let command = CommandId::new();
        self.store_change(Some(project), None, move |store| {
            store.transfer_project_lead(command, project, expected_current, next_lead)
        })
        .await
        .map(|_| ())
    }

    /// Revokes lead authority through a trusted host lifecycle path.
    ///
    /// # Errors
    ///
    /// Returns an error if the expected lead changed or the Store cannot persist the revocation.
    pub async fn revoke_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
    ) -> Result<(), RuntimeError> {
        let command = CommandId::new();
        self.store_change(Some(project), None, move |store| {
            store.revoke_project_lead(command, project, expected_current)
        })
        .await
        .map(|_| ())
    }

    pub(super) async fn active_project_lead_matches(
        &self,
        project: ProjectId,
        run: RunId,
        owner: SeatId,
    ) -> Result<bool, RuntimeError> {
        self.store_call(move |store| {
            let Some(record) = store.run_record(Some(project), run)? else {
                return Ok(false);
            };
            if record.context.owner != owner || record.state != RunState::Running {
                return Ok(false);
            }
            match store.project_lead_designation(project) {
                Ok(designation) => Ok(designation.state == ProjectLeadState::Designated
                    && designation.seat == Some(owner)),
                Err(
                    hull_store::StoreError::ProjectLeadUnavailable
                    | hull_store::StoreError::InvalidProjectLeadDesignation
                    | hull_store::StoreError::ProjectNotFound,
                ) => Ok(false),
                Err(error) => Err(error),
            }
        })
        .await
    }
}
