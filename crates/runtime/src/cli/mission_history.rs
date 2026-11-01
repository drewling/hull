use crate::{ProjectMissionSnapshot, Runtime};
use hull_core::ProjectId;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub(super) async fn mission_list(
    runtime: &Runtime,
    project: ProjectId,
    cancellation: CancellationToken,
) -> Result<Value, super::CliError> {
    if cancellation.is_cancelled() {
        return Ok(cancelled_result(project));
    }

    let snapshot = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Ok(cancelled_result(project)),
        result = runtime.project_mission_snapshot(project) => result?,
    };

    Ok(mission_list_from_snapshot(snapshot))
}

fn mission_list_from_snapshot(snapshot: ProjectMissionSnapshot) -> Value {
    let mut mission_rows = snapshot.missions;
    mission_rows.sort_by_key(|mission| mission.id.to_string());
    let mission_count = mission_rows.len();
    let slice_count = mission_rows.iter().fold(0_usize, |count, mission| {
        count.saturating_add(mission.slices.len())
    });
    let missions = mission_rows
        .into_iter()
        .map(|mission| {
            json!({
                "id": mission.id,
                "name": mission.name,
                "slices": mission.slices.into_iter().map(|slice| {
                    json!({"id": slice.id, "name": slice.name})
                }).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();

    json!({
        "project": snapshot.project,
        "missions": missions,
        "snapshot_cursor": snapshot.cursor,
        "high_water_cursor": snapshot.cursor,
        "scanned_scope": {
            "kind": "complete_project_mission_tree",
            "project": snapshot.project,
            "missions": mission_count,
            "slices": slice_count,
        },
        "omitted_scope": null,
        "continuation": null,
        "has_more": false,
        "complete": true,
        "cancelled": false,
        "restart_required": false,
    })
}

fn cancelled_result(project: ProjectId) -> Value {
    json!({
        "project": project,
        "missions": [],
        "snapshot_cursor": null,
        "high_water_cursor": null,
        "scanned_scope": null,
        "omitted_scope": {"kind": "complete_project_mission_tree", "project": project},
        "continuation": null,
        "has_more": null,
        "complete": false,
        "cancelled": true,
        "restart_required": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    
    





    #[tokio::test]
    async fn cancelled_mission_snapshot_requires_a_fresh_complete_read() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            crate::host_provider_routes_path(root.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();
        let (runtime, project) = super::super::open_runtime(root.path()).await.unwrap();
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let result = mission_list(&runtime, project, cancellation).await.unwrap();

        assert_eq!(result["missions"], json!([]));
        assert_eq!(result["snapshot_cursor"], Value::Null);
        assert_eq!(result["has_more"], Value::Null);
        assert_eq!(result["complete"], false);
        assert_eq!(result["cancelled"], true);
        assert_eq!(result["restart_required"], true);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }


}
