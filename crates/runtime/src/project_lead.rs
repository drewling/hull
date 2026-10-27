use hull_core::{CommandId, OwnerFence, ProjectId, SeatId, Timestamp};
use hull_store::{ProjectLeadDesignation, ProjectLeadProvision, ProjectLeadState};

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// Reads persisted lead availability for a project without inferring it from seat metadata.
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
    pub async fn ensure_default_project_lead(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadProvision, RuntimeError> {
        let command = CommandId::new();
        let seat = SeatId::new();
        self.store_call(move |store| store.ensure_project_lead(command, project, seat))
            .await
    }

    /// Restores a revoked project with a fresh dedicated lead seat.
    ///
    /// This host-only lifecycle operation is intentionally not part of `RuntimeCommand` or tool
    /// registration.
    pub async fn restore_default_project_lead(
        &self,
        project: ProjectId,
    ) -> Result<ProjectLeadProvision, RuntimeError> {
        let command = CommandId::new();
        let seat = SeatId::new();
        self.store_call(move |store| store.restore_project_lead(command, project, seat))
            .await
    }

    /// Transfers lead authority through a trusted host lifecycle path.
    pub async fn transfer_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
        next_lead: SeatId,
    ) -> Result<hull_store::CommitReceipt, RuntimeError> {
        let command = CommandId::new();
        self.store_call(move |store| {
            store.transfer_project_lead(command, project, expected_current, next_lead)
        })
        .await
    }

    /// Revokes lead authority through a trusted host lifecycle path.
    pub async fn revoke_project_lead(
        &self,
        project: ProjectId,
        expected_current: SeatId,
    ) -> Result<hull_store::CommitReceipt, RuntimeError> {
        let command = CommandId::new();
        self.store_call(move |store| store.revoke_project_lead(command, project, expected_current))
            .await
    }

    pub(super) async fn active_project_lead_matches(
        &self,
        project: ProjectId,
        fence: OwnerFence,
    ) -> Result<bool, RuntimeError> {
        self.store_call(move |store| {
            store.validate_owner(fence, Timestamp::now())?;
            match store.project_lead_designation(project) {
                Ok(designation) => Ok(designation.state == ProjectLeadState::Designated
                    && designation.seat == Some(fence.seat)),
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
