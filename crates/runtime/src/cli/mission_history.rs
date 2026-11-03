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
                "goal": mission.goal,
                "done_condition": mission.done_condition,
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
    use hull_core::{EventCursor, MissionId};
    use hull_store::{ProjectMission, ProjectSlice};

    #[test]
    fn mission_snapshot_renders_all_rows_past_the_former_event_limit() {
        const FORMER_EVENT_LIMIT: usize = 100_000;
        let project = ProjectId::new();
        let missions = (0..=FORMER_EVENT_LIMIT)
            .map(|index| ProjectMission {
                id: MissionId::new(),
                name: format!("Mission {index}"),
                goal: None,
                done_condition: None,
                needs_you_count: 0,
                slices: vec![ProjectSlice {
                    id: hull_core::SliceId::new(),
                    name: "Slice".into(),
                    needs_you_count: 0,
                }],
            })
            .collect();
        let snapshot = ProjectMissionSnapshot {
            project,
            cursor: EventCursor::new((FORMER_EVENT_LIMIT + 1) as u64),
            missions,
        };

        let result = mission_list_from_snapshot(snapshot);

        assert_eq!(
            result["missions"].as_array().map(Vec::len),
            Some(FORMER_EVENT_LIMIT + 1)
        );
        assert_eq!(
            result["scanned_scope"]["slices"],
            (FORMER_EVENT_LIMIT + 1) as u64
        );
        assert_eq!(result["snapshot_cursor"], (FORMER_EVENT_LIMIT + 1) as u64);
        assert_eq!(result["has_more"], false);
        assert_eq!(result["complete"], true);
        assert_eq!(result["omitted_scope"], Value::Null);
    }

    #[test]
    fn mission_list_sorts_missions_by_id_and_preserves_slice_order() {
        let project = ProjectId::new();
        let later_id = MissionId::from_uuid(uuid::Uuid::from_u128(2));
        let earlier_id = MissionId::from_uuid(uuid::Uuid::from_u128(1));
        let snapshot = ProjectMissionSnapshot {
            project,
            cursor: EventCursor::new(5),
            missions: vec![
                ProjectMission {
                    id: later_id,
                    name: "Inserted first".into(),
                    goal: None,
                    done_condition: None,
                    needs_you_count: 0,
                    slices: vec![
                        ProjectSlice {
                            id: hull_core::SliceId::from_uuid(uuid::Uuid::from_u128(4)),
                            name: "First inserted slice".into(),
                            needs_you_count: 0,
                        },
                        ProjectSlice {
                            id: hull_core::SliceId::from_uuid(uuid::Uuid::from_u128(3)),
                            name: "Second inserted slice".into(),
                            needs_you_count: 0,
                        },
                    ],
                },
                ProjectMission {
                    id: earlier_id,
                    name: "Inserted second".into(),
                    goal: None,
                    done_condition: None,
                    needs_you_count: 0,
                    slices: Vec::new(),
                },
            ],
        };

        let result = mission_list_from_snapshot(snapshot);
        let missions = result["missions"].as_array().unwrap();

        assert_eq!(missions[0]["id"], earlier_id.to_string());
        assert_eq!(missions[1]["id"], later_id.to_string());
        assert_eq!(missions[1]["slices"][0]["name"], "First inserted slice");
        assert_eq!(missions[1]["slices"][1]["name"], "Second inserted slice");
    }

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

    #[tokio::test]
    async fn mission_list_uses_a_coherent_complete_project_snapshot() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            crate::host_provider_routes_path(root.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();
        let (runtime, project) = super::super::open_runtime(root.path()).await.unwrap();
        let artifacts = root.path().join("artifacts");
        let created = super::super::execute(
            &runtime,
            project,
            &artifacts,
            &super::super::CliCommand::MissionCreate {
                name: "Slice 06".into(),
            },
        )
        .await
        .unwrap();
        let mission = created["mission"].as_str().unwrap().to_owned();
        let created_slice = super::super::execute(
            &runtime,
            project,
            &artifacts,
            &super::super::CliCommand::MissionSlice {
                mission: mission.clone(),
                name: "Mission history".into(),
            },
        )
        .await
        .unwrap();

        let listed = mission_list(&runtime, project, CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(listed["missions"][0]["id"], mission);
        assert_eq!(
            listed["missions"][0]["slices"][0]["id"],
            created_slice["slice"]
        );
        assert_eq!(
            listed["missions"][0]["slices"][0]["name"],
            "Mission history"
        );
        assert_eq!(listed["complete"], true);
        assert_eq!(listed["has_more"], false);
        assert_eq!(listed["omitted_scope"], Value::Null);
        assert!(listed["snapshot_cursor"].as_u64().unwrap() > 0);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
