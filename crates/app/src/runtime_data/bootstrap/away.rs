use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{AwayBriefingPage, AwayInterval, AwayIntervalId, AwayPolicy, SetPresenceInput};

impl RuntimeHostData {
    pub(crate) fn is_accepting_reads(&self) -> bool {
        self.tracker.is_accepting()
    }

    pub async fn load_away_policy(&self) -> Result<AwayPolicy, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_on_executor(
            async move { runtime.away_policy().await.map_err(ProjectLoadError::from) },
        )
        .await
    }

    pub async fn set_away_presence(&self, input: SetPresenceInput) -> Result<(), ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(
                &self.executor,
                async move { runtime.set_presence(input).await },
            )
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    pub async fn load_latest_returned_away_interval(
        &self,
    ) -> Result<Option<AwayInterval>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            runtime
                .latest_returned_away_interval()
                .await
                .map_err(ProjectLoadError::from)
        })
        .await
    }

    pub async fn load_away_briefing_page(
        &self,
        interval: AwayIntervalId,
        cursor: Option<String>,
    ) -> Result<AwayBriefingPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        static FAILED_ONCE: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        #[cfg(feature = "offscreen-capture")]
        if cursor.is_some()
            && std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && let Ok(mode) = std::env::var("HULL_CAPTURE_AWAY_PAGE_ERROR")
            && matches!(mode.as_str(), "1" | "once")
            && self
                .project_contexts
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
            && (mode == "1" || !FAILED_ONCE.swap(true, std::sync::atomic::Ordering::Relaxed))
        {
            return Err(ProjectLoadError::Busy);
        }
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            runtime
                .away_briefing_page(interval, cursor)
                .await
                .map_err(ProjectLoadError::from)
        })
        .await
    }
}
