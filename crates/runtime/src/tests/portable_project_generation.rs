use super::*;
use std::sync::Arc;

#[tokio::test]
async fn dynamic_seat_runs_in_large_team_without_manifest_while_imported_seat_keeps_pin() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        data.path(),
        Arc::new(ScriptedProvider::new(vec![durable_answer()])),
    );
    let project = ProjectId::new();
    let lead = SeatId::new();
    std::fs::create_dir_all(project_root.path().join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.path().join("roles")).unwrap();
    std::fs::write(
        project_root.path().join("roles/lead.md"),
        "Lead instructions",
    )
    .unwrap();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable project"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
    );
    std::fs::write(project_root.path().join(".hull/project.json"), manifest).unwrap();
    runtime
        .import_project_folder(project_root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();
    let added = SeatId::new();
    add_large_team(&runtime, project, added).await;
    std::fs::remove_file(project_root.path().join(".hull/project.json")).unwrap();
    std::fs::write(
        project_root.path().join("roles/lead.md"),
        "Changed instructions",
    )
    .unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "dynamic".into(), added)
        .await
        .unwrap();
    let result = run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        added,
        "Start work",
        32,
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_imported_source_unavailable(&runtime, project, lead, project_root.path()).await;
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn invalid_portable_graphs_report_invalid_without_creating_a_project() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(data.path());
    let project = ProjectId::new();
    let lead = SeatId::new();
    std::fs::create_dir_all(project_root.path().join(".hull")).unwrap();
    std::fs::write(project_root.path().join("lead.md"), "Lead instructions").unwrap();
    let valid = serde_json::json!({
        "version": 1,
        "project": {"id": project, "name": "Portable"},
        "project_lead_seat_id": lead,
        "seats": [{"id": lead, "name": "Lead", "role": "lead", "instructions": "lead.md"}]
    });
    let mut unknown_lead = valid.clone();
    unknown_lead["project_lead_seat_id"] = serde_json::json!(SeatId::new());
    let mut duplicate_seat = valid.clone();
    duplicate_seat["seats"] = serde_json::json!([valid["seats"][0], valid["seats"][0]]);
    let mut unknown_member = valid.clone();
    unknown_member["pods"] = serde_json::json!([{
        "id": hull_core::PodId::new(), "name": "Core", "members": [SeatId::new()]
    }]);
    let mut invalid_and_missing = unknown_lead.clone();
    invalid_and_missing["seats"][0]["instructions"] = serde_json::json!("missing.md");
    let mut blank_project = valid;
    blank_project["project"]["name"] = serde_json::json!(" ");
    for (manifest, missing) in [
        (unknown_lead, false),
        (duplicate_seat, false),
        (unknown_member, false),
        (blank_project, false),
        (invalid_and_missing, true),
    ] {
        std::fs::write(
            project_root.path().join(".hull/project.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let result = runtime
            .import_project_folder(project_root.path().to_path_buf())
            .await;
        assert!(matches!(
            (missing, result),
            (
                false,
                Err(crate::ProjectFolderImportError::Definition(
                    crate::ProjectDefinitionError::Invalid
                ))
            ) | (
                true,
                Err(crate::ProjectFolderImportError::Definition(
                    crate::ProjectDefinitionError::InvalidReference
                ))
            )
        ));
        let page = runtime.list_projects(0, 10).await.unwrap();
        assert!(page.projects.is_empty());
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

async fn add_large_team(runtime: &Runtime, project: ProjectId, added: SeatId) {
    runtime
        .create_seat(project, added, "Lead".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .store_change_with_team_definition(project, Some(project), None, move |store| {
            for index in 0..499 {
                store.create_seat(
                    project,
                    SeatId::new(),
                    &format!("Teammate {index}"),
                    "worker",
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

async fn assert_imported_source_unavailable(
    runtime: &Runtime,
    project: ProjectId,
    lead: SeatId,
    project_root: &std::path::Path,
) {
    for source_state in ["changed", "missing"] {
        if source_state == "missing" {
            std::fs::remove_file(project_root.join("roles/lead.md")).unwrap();
        }
        let task = TaskId::new();
        runtime
            .create_task(project, task, source_state.into(), lead)
            .await
            .unwrap();
        let result = run_task(runtime, RunId::new(), project, task, lead, "Start work", 32).await;
        assert!(
            matches!(
                result,
                Err(RuntimeError::ContextSourceUnavailable
                    | RuntimeError::ContextSourceUnavailableCause(_))
            ),
            "{source_state}: {result:?}"
        );
    }
}

#[tokio::test]
async fn imported_instruction_is_sent_once_on_first_turn_followup_and_retry() {
    for filename in ["lead.md", "AGENTS.md"] {
        let data = tempfile::tempdir().unwrap();
        let project_root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        std::fs::create_dir(project_root.path().join(".hull")).unwrap();
        std::fs::write(
            project_root.path().join(filename),
            "UNIQUE_INSTRUCTION_MARKER",
        )
        .unwrap();
        let manifest = serde_json::json!({"version":1,"project":{"id":project,"name":"Portable"},"project_lead_seat_id":lead,"seats":[{"id":lead,"name":"Lead","role":"lead","instructions":filename}]});
        std::fs::write(
            project_root.path().join(".hull/project.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![
            tool_turn("list", "project.list_seats", serde_json::json!({})),
            vec![Err(hull_providers::ProviderError::RateLimited {
                retry_after: Some(std::time::Duration::ZERO),
            })],
            durable_answer(),
            durable_answer(),
        ]));
        let runtime = test_runtime_with(data.path(), provider.clone());
        runtime
            .import_project_folder(project_root.path().to_path_buf())
            .await
            .unwrap()
            .unwrap();
        let preview = runtime
            .prompt_context(project, lead, crate::PromptContextOptions::default())
            .await
            .unwrap();
        assert_eq!(
            preview
                .combined_prompt
                .matches("UNIQUE_INSTRUCTION_MARKER")
                .count(),
            1,
            "{filename}"
        );
        for _ in 0..2 {
            let task = TaskId::new();
            runtime
                .create_task(project, task, "Test".into(), lead)
                .await
                .unwrap();
            run_task(&runtime, RunId::new(), project, task, lead, "Start", 32)
                .await
                .unwrap();
        }
        provider.requests(|requests| {
            assert_eq!(requests.len(), 4);
            for request in requests {
                let text = format!("{:?}", request.messages);
                assert_eq!(
                    text.matches("UNIQUE_INSTRUCTION_MARKER").count(),
                    1,
                    "{filename}: {text}"
                );
            }
        });
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
