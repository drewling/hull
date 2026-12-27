use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{AwayInterval, AwayIntervalId, AwayPolicy, BriefingItem, SetPresenceInput};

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

    /// The whole briefing for `interval`, read page by page.
    pub async fn load_away_briefing(
        &self,
        interval: AwayIntervalId,
    ) -> Result<Vec<BriefingItem>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_on_executor(async move {
            let mut items = Vec::new();
            let mut cursor = None;
            loop {
                let page = runtime
                    .away_briefing_page(interval, cursor)
                    .await
                    .map_err(ProjectLoadError::from)?;
                items.extend(page.items);
                cursor = page.next_cursor;
                if cursor.is_none() {
                    return Ok(items);
                }
            }
        })
        .await
    }
}
