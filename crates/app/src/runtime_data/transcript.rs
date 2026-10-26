//! Runtime-owned transcript reads, using the same bounded executor as other app reads.
use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData, map_join_error};
use hull_core::{RunId, SeatId, TranscriptCursor};
use hull_runtime::{RuntimeError, TranscriptContentPage};

const TRANSCRIPT_PAGE_LIMIT: usize = 50;
const TRANSCRIPT_PAGE_MAX_BYTES: usize = 1_048_576;

impl RuntimeProjectData {
    /// Find the latest persisted run owned by this seat, matching the CLI transcript fallback.
    pub(crate) async fn load_latest_run_for_seat(
        &self,
        seat: SeatId,
    ) -> Result<Option<RunId>, ProjectLoadError> {
        const STARTUP_LIMIT: usize = 10_000;
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.startup_snapshot(project, STARTUP_LIMIT).await
            })
            .await
            .map_err(map_join_error)?
            .map(|snapshot| {
                snapshot
                    .runs
                    .into_iter()
                    .rev()
                    .find(|record| record.context.owner.seat == seat)
                    .map(|record| record.context.run)
            })
            .map_err(ProjectLoadError::from)
    }

    /// Load one bounded page of verified transcript content for this project's run.
    pub(crate) async fn load_transcript_content_page(
        &self,
        run: RunId,
        after: Option<TranscriptCursor>,
    ) -> Result<TranscriptContentPage, ProjectLoadError> {
        if after.is_some_and(|cursor| cursor.project() != self.project || cursor.run() != run) {
            return Err(ProjectLoadError::from(RuntimeError::InvalidProjectCommand));
        }
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .transcript_content_page(
                        project,
                        run,
                        after,
                        TRANSCRIPT_PAGE_LIMIT,
                        TRANSCRIPT_PAGE_MAX_BYTES,
                    )
                    .await
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }
}
