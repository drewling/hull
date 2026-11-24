use hull_core::{ProjectId, ProjectLeadDesignation, RunId, SeatId};
use hull_store::ProjectLeadProvision;

use crate::team_definition_file::ProjectTeamDefinitionWritePolicy;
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
    /// This is a host lifecycle operation, not a model command or tool.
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
        let preparation = self.prepare_project_team_definition(project).await?;
        let provision = self
            .store_call(move |store| {
                if let Some(caller) = caller {
                    store.ensure_project_lead_for_run_owner(
                        project,
                        seat,
                        initial_model.as_ref(),
                        caller,
                    )
                } else {
                    store.ensure_project_lead(project, seat, initial_model.as_ref())
                }
            })
            .await?;
        if provision.created {
            self.write_project_team_definition_after_change(
                project,
                preparation,
                ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            )
            .await?;
            self.notify_project_team_definition_change(Some(project));
        }
        Ok(provision)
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
        self.store_change_with_team_definition(
            project,
            Some(project),
            None,
            ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
            move |store| store.transfer_project_lead(project, expected_current, next_lead),
        )
        .await
        .map(|_| ())
    }
}
