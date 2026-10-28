use super::{ProjectRecentlyDoneItem, ProjectRecentlyDonePage, Runtime, RuntimeError};
use hull_core::{EventCursor, ProjectId};
use serde::{Deserialize, Serialize};

/// Project Home Recently done, limited to currently accepted work.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecentlyDoneSnapshot {
    pub project: ProjectId,
    pub items: Vec<ProjectRecentlyDoneItem>,
    pub has_more: bool,
    /// Durable Store cursor captured with the accepted-work records.
    pub work_cursor: EventCursor,
}

impl Runtime {
    /// Reads the bounded accepted-work subset for Project Home Recently done.
    ///
    /// Queue closure is not task acceptance. The returned authored outcome describes the work
    /// revision whose evidence was accepted; it is not generated result text. The returned time
    /// is the user's acceptance time. All fields and the cursor come from one Store transaction.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down before the read starts or the Store read fails.
    pub async fn project_recently_done(
        &self,
        project: ProjectId,
    ) -> Result<ProjectRecentlyDoneSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let page = self
            .store_call(move |store| store.project_recently_done(project))
            .await?;
        Ok(project_recently_done_snapshot(page))
    }
}

fn project_recently_done_snapshot(page: ProjectRecentlyDonePage) -> ProjectRecentlyDoneSnapshot {
    ProjectRecentlyDoneSnapshot {
        project: page.project,
        items: page.items,
        has_more: page.has_more,
        work_cursor: page.work_cursor,
    }
}
