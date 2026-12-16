use super::*;
use std::sync::Arc;

async fn run_once(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    let task = TaskId::new();
    runtime
        .create_task(project, task, "work".into(), seat)
        .await
        .unwrap();
    run_task(runtime, RunId::new(), project, task, seat, "go", 32)
        .await
        .unwrap();
}

/// System text of the most recent provider request.
fn last_system_text(provider: &ScriptedProvider) -> String {
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[tokio::test]
async fn edited_instructions_reach_the_next_run_and_survive_reopen() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        durable_answer(),
        durable_answer(),
        durable_answer(),
        durable_answer(),
    ]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    let initial = runtime.hull_instructions().await.unwrap();
    assert_eq!(initial.text, None);
    runtime
        .set_seat_role_prompt(project, seat, Some("ROLE-ALPHA".into()))
        .await
        .unwrap();
    let saved = runtime
        .save_hull_instructions("GLOBAL-BETA".into(), initial.revision.clone())
        .await
        .unwrap();
    assert_eq!(saved.text.as_deref(), Some("GLOBAL-BETA"));
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(system.contains("ROLE-ALPHA") && system.contains("GLOBAL-BETA"));

    let preview = runtime
        .prompt_context(project, seat, PromptContextOptions::default())
        .await
        .unwrap();
    assert!(preview.combined_prompt.contains("ROLE-ALPHA"));
    assert!(preview.layers.iter().any(|layer| {
        layer.kind == crate::PromptLayerKind::GlobalInstructions
            && layer.source.as_deref() == Some(saved.path.as_path())
    }));

    // A stale revision is rejected and leaves the file alone.
    let stale = runtime
        .save_hull_instructions("LOST".into(), initial.revision)
        .await;
    assert!(matches!(stale, Err(RuntimeError::HullInstructionsChanged)));
    assert_eq!(
        runtime.hull_instructions().await.unwrap().text.as_deref(),
        Some("GLOBAL-BETA")
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();

    let provider = Arc::new(ScriptedProvider::new(vec![
        durable_answer(),
        durable_answer(),
    ]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(system.contains("ROLE-ALPHA") && system.contains("GLOBAL-BETA"));

    runtime
        .set_seat_role_prompt(project, seat, None)
        .await
        .unwrap();
    let current = runtime.hull_instructions().await.unwrap();
    let cleared = runtime
        .save_hull_instructions("  \n".into(), current.revision)
        .await
        .unwrap();
    assert_eq!(cleared.text, None);
    assert!(!cleared.path.exists());
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(!system.contains("ROLE-ALPHA") && !system.contains("GLOBAL-BETA"));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn invalid_instruction_edits_are_rejected() {
    let data = tempfile::tempdir().unwrap();
    let runtime = test_runtime(data.path());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    assert!(
        runtime
            .set_seat_role_prompt(project, seat, Some("  ".into()))
            .await
            .is_err()
    );
    assert!(
        runtime
            .set_seat_role_prompt(project, SeatId::new(), Some("x".into()))
            .await
            .is_err()
    );
    let revision = runtime.hull_instructions().await.unwrap().revision;
    let oversized = "x".repeat(crate::prompt_context::MAX_INSTRUCTION_BYTES + 1);
    assert!(matches!(
        runtime.save_hull_instructions(oversized, revision).await,
        Err(RuntimeError::HullInstructionsTooLarge)
    ));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn seats_can_load_builtin_guides_without_carrying_them_in_every_prompt() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    let guides = crate::skills::SkillRegistry::discover(None, None);
    let prompts = [system.as_str(), crate::tools::host::HULL_LEAD_PROMPT];
    for name in ["hull-app", "hull-internals"] {
        assert!(prompts.iter().all(|prompt| prompt.contains(name)));
        assert!(guides.entries().iter().any(|entry| entry.name == name));
    }
    for entry in guides.entries() {
        let guide = guides.load_for_model(&entry.name).unwrap();
        assert!(!guide.body.trim().is_empty());
        for paragraph in guide.body.split("\n\n").skip(1) {
            let text = paragraph.trim();
            assert!(
                text.is_empty() || prompts.iter().all(|prompt| !prompt.contains(text)),
                "{}",
                entry.name
            );
        }
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

/// A brief-only seat says so when created, and its role can be added without replacing it.
#[tokio::test]
async fn a_role_added_to_a_brief_only_seat_reaches_every_task() {
    let data = tempfile::tempdir().unwrap();
    let project_root = data.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let created = Arc::new(std::sync::Mutex::new(String::new()));
    let seen = created.clone();
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call, messages| {
            let last = messages
                .iter()
                .flat_map(Message::content)
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
                    _ => None,
                })
                .next_back()
                .unwrap_or_default();
            match call {
                0 => tool_turn(
                    "create",
                    "project.create_seat",
                    serde_json::json!({"name":"Reviewer","instructions":"BRIEF-ONCE"}),
                ),
                1 => {
                    let id = last.split("Reviewer (").nth(1).unwrap()[..36].to_owned();
                    *seen.lock().unwrap() = last;
                    tool_turn(
                        "role",
                        "project.seat_role_prompt",
                        serde_json::json!({"seat":id,"role_prompt":"ROLE-ALWAYS"}),
                    )
                }
                2 => {
                    assert!(last.contains("ROLE-ALWAYS"), "{last}");
                    text_turn("ready")
                }
                _ => text_turn("done"),
            }
        },
    ));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, lead, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    project_file_tools::create_file_project_and_task(&runtime, project, lead, task, &project_root)
        .await;
    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        lead,
        "add a reviewer",
        64,
    )
    .await
    .unwrap();
    let created = created.lock().unwrap().clone();
    assert!(created.contains("NO role_prompt"), "{created}");

    let roster = runtime.project_roster(project, 10).await.unwrap();
    let reviewer = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Reviewer")
        .unwrap()
        .id;
    let calls = provider.requests(<[_]>::len);
    assert_eq!(calls, 3, "setting a role starts no turn");
    for _ in 0..2 {
        run_once(&runtime, project, reviewer).await;
        assert!(last_system_text(&provider).contains("ROLE-ALWAYS"));
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
