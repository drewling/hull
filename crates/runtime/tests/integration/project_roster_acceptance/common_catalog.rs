use super::*;
use hull_runtime::DeliverSeatMessageInput;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One end-to-end multi-seat path keeps read-before-edit ordering and target effects together."
)]
async fn every_seat_can_use_common_tools_in_an_explicit_project() {
    let root = TempDir::new().unwrap();
    let source_root = root.path().join("source");
    let target_root = root.path().join("target");
    std::fs::create_dir_all(&source_root).unwrap();
    std::fs::create_dir_all(&target_root).unwrap();
    let target_root = std::fs::canonicalize(target_root).unwrap();
    for index in 0..3 {
        std::fs::write(
            target_root.join(format!("brief-{index}.txt")),
            "Target project brief",
        )
        .unwrap();
    }
    let source = ProjectId::new();
    let target = ProjectId::new();
    let missing = ProjectId::new();
    let mission = hull_core::MissionId::new();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .create_project(target, "Target", &target_root)
        .unwrap();
    store
        .create_mission(hull_core::CreateMissionInput {
            project: target,
            mission,
            name: "Existing mission".into(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let target_seat = SeatId::new();
    let target_pod = hull_core::PodId::new();
    store
        .create_pod(hull_core::CreatePodInput {
            project: target,
            pod: target_pod,
            name: "Existing pod".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    let worker = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(
        (0..3)
            .flat_map(|index| {
                [
                    tool_turn(
                        &format!("seats-{index}"),
                        "project.list_seats",
                        serde_json::json!({"project_id": target}),
                    ),
                    tool_turn(
                        &format!("work-{index}"),
                        "project.list_active_work",
                        serde_json::json!({"project_id": target}),
                    ),
                    tool_turn(
                        &format!("pod-{index}"),
                        "project.create_pod",
                        serde_json::json!({"project_id": target, "name": format!("Pod {index}")}),
                    ),
                    tool_turn(
                        &format!("mission-{index}"),
                        "project.create_mission",
                        serde_json::json!({"project_id": target, "name": format!("Mission {index}")}),
                    ),
                    tool_turn(
                        &format!("new-seat-{index}"),
                        "project.create_seat",
                        serde_json::json!({"project_id": target, "name": format!("New seat {index}"), "instructions": "Read the project brief"}),
                    ),
                    tool_turn(
                        &format!("slice-{index}"),
                        "project.create_slice",
                        serde_json::json!({"project_id": target, "mission_id": mission, "name": format!("Slice {index}")}),
                    ),
                    tool_turn(
                        &format!("read-{index}"),
                        "project.read_file",
                        serde_json::json!({"project_id": target, "path": format!("brief-{index}.txt")}),
                    ),
                    tool_turn(
                        &format!("edit-{index}"),
                        "project.edit",
                        serde_json::json!({"project_id": target, "path": format!("brief-{index}.txt"), "old_string": "Target project brief", "new_string": "edited by seat"}),
                    ),
                    tool_turn(
                        &format!("missing-{index}"),
                        "project.read_file",
                        serde_json::json!({"project_id": missing, "path": "brief.txt"}),
                    ),
                    tool_turn(
                        &format!("write-{index}"),
                        "project.write_file",
                        serde_json::json!({"project_id": target, "path": format!("created-{index}.txt"), "content": "written by seat", "expected_hash": null}),
                    ),
                    tool_turn(
                        &format!("shell-{index}"),
                        "shell",
                        serde_json::json!({"project_id": target, "command": "pwd"}),
                    ),
                    tool_turn(
                        &format!("grep-{index}"),
                        "project.grep",
                        serde_json::json!({"project_id": target, "pattern": "written", "path": format!("created-{index}.txt")}),
                    ),
                    tool_turn(
                        &format!("glob-{index}"),
                        "project.glob",
                        serde_json::json!({"project_id": target, "pattern": "created-*.txt"}),
                    ),
                    tool_turn(
                        &format!("patch-{index}"),
                        "project.apply_patch",
                        serde_json::json!({"project_id": target, "patch": format!("*** Begin Patch\n*** Add File: patch-{index}.txt\n+patched by seat\n*** End Patch")}),
                    ),
                    tool_turn(
                        &format!("rename-{index}"),
                        "project.rename_seat",
                        serde_json::json!({"project_id": target, "seat": target_seat, "name": format!("Renamed {index}")}),
                    ),
                    text_turn("Read and updated the target project"),
                ]
            })
            .chain([
                "project.cancel_own_routine", "project.cancel_work", "project.complete_work",
                "project.create_own_routine", "project.create_routine", "project.list_missions",
                "project.list_own_routines", "project.read_work_outcome", "project.rename_pod",
                "project.set_seat_pod", "project.set_working_directory", "project.update_lead_seat_instructions",
            ].into_iter().enumerate().map(|(index, name)| tool_turn(&format!("missing-project-{index}"), name, serde_json::json!({}))))
            .chain([
                tool_turn("target-missions", "project.list_missions", serde_json::json!({"project_id": target})),
                tool_turn("unavailable-missions", "project.list_missions", serde_json::json!({"project_id": missing})),
                tool_turn("target-rename-pod", "project.rename_pod", serde_json::json!({"project_id": target, "pod":target_pod,"name":"Updated pod"})),
                tool_turn("target-set-pod", "project.set_seat_pod", serde_json::json!({"project_id": target, "seat":target_seat,"pod":target_pod})),
                tool_turn("unavailable-rename-pod", "project.rename_pod", serde_json::json!({"project_id": missing, "pod":target_pod,"name":"Bad"})),
                tool_turn("unavailable-set-pod", "project.set_seat_pod", serde_json::json!({"project_id": missing, "seat":target_seat,"pod":target_pod})),
                text_turn("Done."),
            ])
            .collect(),
    ));
    let provider_id = ProviderId::from("common-catalog-provider");
    let route = RouteId::from("common-catalog-route");
    let shell_environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.path().as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let mut tools = hull_runtime::host_tool_registrations(source, &source_root, root.path());
    tools.push(ToolRegistration::skill(root.path()));
    drop(store);
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        tools,
        Some(shell_environment),
    )
    .await
    .unwrap();
    runtime
        .create_project(source, "Source".into(), source_root)
        .await
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
        .create_seat(source, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_seat(target, target_seat, "Target worker".into(), "worker".into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(source)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    send_host(&runtime, &route).await;
    for seat in [lead, worker] {
        run_team_request(&runtime, source, seat, &route).await;
    }
    send_host(&runtime, &route).await;
    provider.requests(|requests| {
        let final_request = requests.last().unwrap();
        let missing = final_request.messages.iter().flat_map(Message::content).filter(|block| matches!(block,
            ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == "project_required")
        )).count();
        assert_eq!(missing, 3);
        let blocks = final_request.messages.iter().flat_map(Message::content).collect::<Vec<_>>();
        let result_for = |provider_id: &str| {
            let call_id = blocks.iter().find_map(|block| match block {
                ContentBlock::ToolCall(call) if call.provider_call_id().is_some_and(|id| id.as_str() == provider_id) => Some(call.id()),
                _ => None,
            }).unwrap();
            blocks.iter().find_map(|block| match block {
                ContentBlock::ToolResult(result) if result.call_id() == call_id => Some(result.outcome()),
                _ => None,
            }).unwrap()
        };
        assert!(matches!(result_for("missing-project-0"), hull_core::ToolOutcome::Error { code, message } if code == "unknown_tool" && message.contains("send_message")));
        assert!(matches!(result_for("missing-project-5"), hull_core::ToolOutcome::Error { code, message } if code == "project_required" && message.contains("project_id")));
        assert!(matches!(result_for("target-missions"), hull_core::ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Existing mission")))));
        assert!(matches!(result_for("unavailable-missions"), hull_core::ToolOutcome::Error { code, .. } if code == "not_authorized"));
        assert!(matches!(result_for("target-rename-pod"), hull_core::ToolOutcome::Success { .. }));
        assert!(matches!(result_for("target-set-pod"), hull_core::ToolOutcome::Success { .. }));
        for name in ["unavailable-rename-pod", "unavailable-set-pod"] {
            assert!(matches!(result_for(name), hull_core::ToolOutcome::Error { code, .. } if code == "not_authorized"));
        }
    });
    assert_catalog_and_results(&provider, target, target_seat, &target_root);
    let roster = runtime.project_roster(target, 100).await.unwrap();
    assert!(
        roster
            .pods
            .iter()
            .any(|pod| pod.id == target_pod && pod.name == "Updated pod")
    );
    assert!(
        roster
            .seats
            .iter()
            .any(|seat| seat.id == target_seat && seat.pod == Some(target_pod))
    );
    assert!(
        roster
            .seats
            .iter()
            .any(|seat| seat.id == target_seat && seat.name == "Renamed 2")
    );
    for index in 0..3 {
        assert!(
            roster
                .pods
                .iter()
                .any(|pod| pod.name == format!("Pod {index}"))
        );
        assert!(
            roster
                .seats
                .iter()
                .any(|seat| seat.name == format!("New seat {index}"))
        );
        assert_eq!(
            std::fs::read_to_string(target_root.join(format!("created-{index}.txt"))).unwrap(),
            "written by seat"
        );
        assert_eq!(
            std::fs::read_to_string(target_root.join(format!("brief-{index}.txt"))).unwrap(),
            "edited by seat"
        );
        assert_eq!(
            std::fs::read_to_string(target_root.join(format!("patch-{index}.txt"))).unwrap(),
            "patched by seat\n"
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn hull_lead_and_worker_load_the_same_user_skill() {
    let root = TempDir::new().unwrap();
    let project_root = root.path().join("project");
    let user_root = root.path().join("home");
    std::fs::create_dir_all(&project_root).unwrap();
    let skill = user_root.join(".agents/skills/review/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: review\ndescription: Shared review\n---\nShared user instructions\n",
    )
    .unwrap();
    let skill = skill.canonicalize().unwrap();
    let provider = Arc::new(ScriptedProvider::new(
        (0..3)
            .flat_map(|index| {
                [
                    tool_turn(
                        &format!("skill-{index}"),
                        "skill",
                        serde_json::json!({"name":"review"}),
                    ),
                    text_turn("Skill loaded."),
                ]
            })
            .collect(),
    ));
    let project = ProjectId::new();
    let worker = SeatId::new();
    let route = RouteId::from("shared-skill");
    let provider_id = ProviderId::from("shared-skill-provider");
    let environment = hull_runtime::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), user_root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let mut tools = hull_runtime::host_tool_registrations(project, &project_root, root.path());
    tools.push(ToolRegistration::skill(&user_root));
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        tools,
        Some(environment),
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project".into(), project_root)
        .await
        .unwrap();
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    send_host(&runtime, &route).await;
    for seat in [lead, worker] {
        run_team_request(&runtime, project, seat, &route).await;
    }
    provider.requests(|requests| {
        let skill_schema = |index: usize| requests[index].tools.iter().find(|tool| tool.name == "skill").unwrap().schema.clone();
        assert_eq!(skill_schema(0), skill_schema(2));
        assert_eq!(skill_schema(0), skill_schema(4));
        for index in [0, 2, 4] {
            assert!(requests[index + 1].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Shared user instructions") && text.contains(skill.to_str().unwrap()))))
            )));
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn send_host(runtime: &Runtime, route: &RouteId) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Inspect the target project".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

fn assert_catalog_and_results(
    provider: &ScriptedProvider,
    target: ProjectId,
    target_seat: SeatId,
    target_root: &std::path::Path,
) {
    provider.requests(|requests| {
        let names = |index: usize| requests[index].tools.iter().map(|tool| tool.name.as_str()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names(16), names(32), "project lead and worker tool catalogs differ");
        // Hull chat offers the shared catalog minus the actions that belong to a project seat.
        let seat_owned = [
            "project.cancel_own_routine", "project.cancel_work", "project.complete_work",
            "project.create_own_routine", "project.create_routine", "project.list_own_routines",
            "project.read_routine_status", "project.read_work_outcome", "project.set_working_directory",
            "project.update_lead_seat_instructions",
        ].into_iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            names(16).difference(&names(0)).copied().collect::<std::collections::BTreeSet<_>>(),
            seat_owned,
            "Hull chat must differ from a seat only by seat-owned actions"
        );
        let called = requests[15].messages.iter().flat_map(Message::content).filter_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call.name()),
            _ => None,
        }).collect::<std::collections::BTreeSet<_>>();
        assert!(!called.is_empty(), "scripted tool calls must be present");
        assert!(called.is_subset(&names(0)), "scripted tools must be advertised");
        let schema = |index: usize, name: &str| requests[index].tools.iter().find(|tool| tool.name == name).unwrap().schema.clone();
        let project_reads = ["project.list_seats", "project.list_active_work", "project.list_retained_worktrees"];
        for name in names(0) {
            if name != "project.read_task_result" && !project_reads.contains(&name) {
                assert_eq!(schema(0, name), schema(16, name), "{name}");
                assert_eq!(schema(0, name), schema(32, name), "{name}");
            }
        }
        for name in project_reads {
            assert!(schema(0, name)["required"].as_array().unwrap().contains(&serde_json::json!("project_id")), "{name}");
            let local = schema(16, name);
            assert_eq!(local, schema(32, name), "{name}");
            assert!(local.get("required").is_none_or(|fields| fields == &serde_json::json!([])), "{name}");
        }
        let host_result = schema(0, "project.read_task_result");
        let project_result = schema(16, "project.read_task_result");
        assert_eq!(project_result, schema(32, "project.read_task_result"));
        assert!(host_result["required"].as_array().unwrap().contains(&serde_json::json!("project_id")));
        assert!(project_result["properties"].get("project_id").is_none());
        assert_eq!(host_result["properties"]["cursor"]["type"], "string");
        assert_eq!(host_result["properties"]["cursor"], project_result["properties"]["cursor"]);
        for index in [1, 17, 33] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text }
                        if text.contains(&target_seat.to_string())))))));
        }
        for index in [2, 18, 34] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text }
                        if text.contains(&target.to_string()) || text.contains("items")))))));
        }
        for index in [4, 20, 36] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Created mission")))))));
        }
        for index in [5, 21, 37] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Created seat")))))));
        }
        for index in [6, 22, 38] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Created slice")))))));
        }
        for index in [7, 23, 39] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Target project brief")))))));
        }
        for index in [9, 25, 41] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Error { code, .. } if code == "not_authorized"))));
        }
        for index in [11, 27, 43] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains(target_root.to_str().unwrap())))))));
        }
        for index in [15, 31, 47] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Renamed seat")))))));
        }
        for index in [12, 28, 44, 13, 29, 45] {
            assert!(requests[index].messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), hull_core::ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("created-")))))));
        }
    });
}
