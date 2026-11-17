use hull_core::{ProjectId, ProjectLeadDesignation, RunId, SeatId};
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
        self.provision_project_lead(project, None).await
    }

    pub(crate) async fn provision_project_lead(
        &self,
        project: ProjectId,
        caller: Option<(RunId, SeatId)>,
    ) -> Result<ProjectLeadProvision, RuntimeError> {
        let seat = SeatId::new();
        let initial_model = self.initial_seat_model()?;
        let inner = self.inner.clone();
        self.store_call(move |store| {
            let provision = if let Some(caller) = caller {
                store.ensure_project_lead_for_run_owner(
                    project,
                    seat,
                    initial_model.as_ref(),
                    caller,
                )?
            } else {
                store.ensure_project_lead(project, seat, initial_model.as_ref())?
            };
            if provision.created {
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
        let seat = SeatId::new();
        let initial_model = self.initial_seat_model()?;
        let inner = self.inner.clone();
        self.store_call(move |store| {
            let provision = store.restore_project_lead(project, seat, initial_model.as_ref())?;
            if provision.created {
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
        self.store_change(Some(project), None, move |store| {
            store.transfer_project_lead(project, expected_current, next_lead)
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
        self.store_change(Some(project), None, move |store| {
            store.revoke_project_lead(project, expected_current)
        })
        .await
        .map(|_| ())
    }
}
