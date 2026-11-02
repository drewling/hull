//! Seat control operations run on the shared Runtime driver. This module is
//! included as a child of `bootstrap` so raw Runtime and executor stay private.

use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::{Actor, CommandId, ControlHolderId, Generation, ProjectId, RunId, SeatId};
use hull_runtime::{ControlLease, RuntimeCommand, SeatControlAcquisition};

#[derive(Clone, Copy, Debug)]
pub struct SeatControlRequest {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Option<Generation>,
    pub control_revision: u64,
    pub holder: ControlHolderId,
}

impl RuntimeProjectData {
    pub async fn cancel_run(&self, command: CommandId, run: RunId) -> Result<(), ProjectLoadError> {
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
                    .submit(RuntimeCommand::Cancel {
                        command_id: command,
                        run,
                    })
                    .await
                    .map(|_| ())
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// First takeover phase. This protects delivery but does not grant the lease.
    pub async fn request_seat_control(
        &self,
        command: CommandId,
        request: SeatControlRequest,
    ) -> Result<CommandId, ProjectLoadError> {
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
                    .request_seat_control(
                        command,
                        request.project,
                        request.seat,
                        request.generation,
                        request.control_revision,
                        Actor::User,
                        request.holder,
                    )
                    .await
                    .map(|_| command)
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Explicit acknowledgement phase. Runtime only returns a lease after execution is quiescent.
    pub async fn acquire_seat_control(
        &self,
        command: CommandId,
        request_id: CommandId,
        request: SeatControlRequest,
    ) -> Result<SeatControlAcquisition, ProjectLoadError> {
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
                    .acquire_seat_control(
                        command,
                        request_id,
                        request.project,
                        request.seat,
                        request.generation,
                        // request_seat_control advances the durable revision exactly once before
                        // acquisition; acquire validates against that protected revision.
                        request.control_revision + 1,
                        Actor::User,
                        request.holder,
                    )
                    .await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn handback_seat_control(
        &self,
        command: CommandId,
        lease: ControlLease,
    ) -> Result<(), ProjectLoadError> {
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
                    .handback_seat_control(command, &lease, Actor::User)
                    .await
                    .map(|_| ())
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
    }
}
