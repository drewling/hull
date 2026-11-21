use hull_core::ProjectId;
use hull_runtime::ProjectMcpStartupSnapshot;

use super::RuntimeHostData;

pub(crate) enum McpStartupSnapshotState {
    NoObservation,
    Unavailable,
    Snapshot {
        snapshot: ProjectMcpStartupSnapshot,
        project_open_issue_recorded: bool,
    },
}

impl RuntimeHostData {
    /// Reads the last successful MCP registration snapshot without reopening the project.
    pub(crate) async fn mcp_startup_snapshot_state(
        &self,
        project: ProjectId,
    ) -> McpStartupSnapshotState {
        let runtime = self.runtime.clone();
        let project_contexts = self.project_contexts.clone();
        self.run_on_executor(async move {
            let observation = runtime.project_mcp_startup_snapshot(project);
            let project_open_issue_recorded =
                project_contexts.recovery_issue(project).await.is_some();
            let state = match observation {
                Ok(Some(snapshot)) => McpStartupSnapshotState::Snapshot {
                    snapshot,
                    project_open_issue_recorded,
                },
                Ok(None) if project_open_issue_recorded => McpStartupSnapshotState::Unavailable,
                Ok(None) => McpStartupSnapshotState::NoObservation,
                Err(_) => McpStartupSnapshotState::Unavailable,
            };
            Ok(state)
        })
        .await
        .unwrap_or(McpStartupSnapshotState::Unavailable)
    }
}
