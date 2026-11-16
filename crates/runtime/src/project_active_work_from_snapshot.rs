use super::{
    ProjectActiveWorkSnapshot, Runtime, RuntimeError,
    project_active_work::project_active_work_snapshot_with_seat_view,
};
use hull_core::{ProjectId, SeatViewSnapshot};

impl Runtime {
    /// Reads Project Home Active work using a seat snapshot already loaded for the same page.
    ///
    /// Work facts still come from one Store transaction. Active-seat facts and
    /// `seat_snapshot` freshness are derived from the supplied snapshot, avoiding a duplicate
    /// seat-view read. A snapshot for another project is treated as unknown, never reused.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down before the read starts or the Store work
    /// projection cannot be read.
    pub async fn project_active_work_snapshot_with_seat_view(
        &self,
        project: ProjectId,
        seat_snapshot: &SeatViewSnapshot,
    ) -> Result<ProjectActiveWorkSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let work = self
            .store_call(move |store| store.project_active_work(project))
            .await?;
        Ok(project_active_work_snapshot_with_seat_view(
            work,
            seat_snapshot,
            &self.observed_project_runs(project),
        ))
    }
}
