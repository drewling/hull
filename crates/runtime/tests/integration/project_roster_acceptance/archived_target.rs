use super::*;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise archived-target creation from all three seat kinds and verify durable state."
)]
async fn every_seat_rejects_team_creation_in_an_archived_project() {
    let root = TempDir::new().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    std::fs::create_dir_all(&source_root).unwrap();
    std::fs::create_dir_all(&target_root).unwrap();
    let source = ProjectId::new();
    let target = ProjectId::new();
    let mission = hull_core::MissionId::new();
    let provider = Arc::new(ScriptedProvider::new((0..3).flat_map(|index| [
        tool_calls_turn(&[
            (&format!("pod-{index}"), "project.create_pod", serde_json::json!({"project_id":target,"name":format!("Forbidden pod {index}")})),
            (&format!("seat-{index}"), "project.create_seat", serde_json::json!({"project_id":target,"name":format!("Forbidden seat {index}"),"instructions":"Test instructions"})),
            (&format!("mission-{index}"), "project.create_mission", serde_json::json!({"project_id":target,"name":format!("Forbidden mission {index}")})),
            (&format!("slice-{index}"), "project.create_slice", serde_json::json!({"project_id":target,"mission_id":mission,"name":format!("Forbidden slice {index}")})),
        ]),
        text_turn("done"),
    ]).collect()));
    let route = RouteId::from("archive-route");
    let database = root.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    store
        .create_project(target, "Target", &target_root.canonicalize().unwrap())
        .unwrap();
    store
        .create_mission(hull_core::CreateMissionInput {
            project: target,
            mission,
            name: "Existing".into(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    drop(store);
    let (routes, providers) = crate::scripted_registry(
        route.clone(),
        "archive-provider",
        "scripted",
        provider.clone(),
    );
    let runtime = Runtime::open_with_providers(root.path(), routes, providers)
        .await
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    let worker = SeatId::new();
    runtime
        .create_seat(source, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let lead = crate::default_lead(&runtime, source).await;
    runtime.archive_project(target, true).await.unwrap();
    crate::tell_seat(
        &runtime,
        runtime.hull_seat_id(),
        route.clone(),
        RunId::new(),
        "Create the team",
    )
    .await;
    for seat in [lead, worker] {
        run_team_request(&runtime, source, seat, &route).await;
    }
    provider.requests(|requests| {
        for index in [1, 3, 5] {
            let outcomes: Vec<_> = requests[index]
                .messages
                .iter()
                .flat_map(Message::content)
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome()),
                    _ => None,
                })
                .collect();
            let codes: Vec<_> = outcomes
                .iter()
                .map(|outcome| match outcome {
                    hull_core::ToolOutcome::Error { code, .. } => code.as_str(),
                    _ => "unexpected outcome",
                })
                .collect();
            assert_eq!(
                codes,
                [
                    "team_command_failed",
                    "seat_creation_failed",
                    "project_archived",
                    "project_archived"
                ]
            );
        }
    });
    let roster = runtime.project_roster(target, 100).await.unwrap();
    assert!(roster.pods.is_empty());
    assert!(roster.seats.is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let tree = Store::open(&database)
        .unwrap()
        .project_mission_snapshot(target)
        .unwrap();
    assert_eq!(tree.missions.len(), 1);
    assert_eq!(tree.missions[0].id, mission);
    assert!(tree.missions[0].slices.is_empty());
}
