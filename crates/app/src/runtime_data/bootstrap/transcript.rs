//! Runtime-owned transcript reads, using the same bounded executor as other app reads.
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData, map_join_error};
use crate::seat_view::SeatViewTarget;
use hull_core::{RunId, TranscriptCursor};
use hull_runtime::{RuntimeError, SeatTranscriptRun, TranscriptContentPage};

const TRANSCRIPT_PAGE_LIMIT: usize = 50;
const TRANSCRIPT_PAGE_MAX_BYTES: usize = 1_048_576;

impl RuntimeHostData {
    /// Load this seat's runs newest first with each task's original user input.
    pub(crate) async fn load_seat_transcript_runs(
        &self,
        target: SeatViewTarget,
    ) -> Result<Vec<SeatTranscriptRun>, ProjectLoadError> {
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        let project = target.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.seat_transcript_runs(project, target.seat).await
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Load the newest persisted response usage for this seat.
    pub(crate) async fn load_latest_context_usage(
        &self,
        target: SeatViewTarget,
    ) -> Result<Option<hull_runtime::ContextUsage>, ProjectLoadError> {
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .latest_context_usage_for_seat(target.project, target.seat)
                    .await
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Load one bounded page of verified transcript content for this seat's run.
    pub(crate) async fn load_transcript_content_page(
        &self,
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
    ) -> Result<TranscriptContentPage, ProjectLoadError> {
        let project = target.project;
        if after.is_some_and(|cursor| cursor.project() != project || cursor.run() != run) {
            return Err(ProjectLoadError::from(RuntimeError::InvalidProjectCommand));
        }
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
