use super::*;
use std::sync::Arc;

async fn run_once(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    let task = TaskId::new();
    runtime
        .create_task(project, task, "work".into(), seat)
        .await
        .unwrap();
    generate_command(
        runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "go",
        Some(32),
    )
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

/// Text unique to the on-demand hull-app guide; the initial prompt must only point to it.
const APP_GUIDE_TEXT: &str = "Agents cannot change a seat's model";

#[tokio::test]
async fn initial_prompts_point_to_the_app_guide_without_carrying_it() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(system.contains("hull-app") && !system.contains(APP_GUIDE_TEXT));
    assert!(crate::tools::host::HULL_LEAD_PROMPT.contains("hull-app"));
    assert!(!crate::tools::host::HULL_LEAD_PROMPT.contains(APP_GUIDE_TEXT));
    assert!(
        crate::skills::builtin_skill_body("hull-app")
            .unwrap()
            .contains(APP_GUIDE_TEXT)
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

/// Text unique to the on-demand hull-internals guide; the initial prompt must only point to it.
const INTERNALS_GUIDE_TEXT: &str = "Writes and claims go through one lock";

#[tokio::test]
async fn initial_prompts_point_to_the_internals_guide_without_carrying_it() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(system.contains("hull-internals") && !system.contains(INTERNALS_GUIDE_TEXT));
    assert!(crate::tools::host::HULL_LEAD_PROMPT.contains("hull-internals"));
    assert!(!crate::tools::host::HULL_LEAD_PROMPT.contains(INTERNALS_GUIDE_TEXT));
    assert!(
        crate::skills::builtin_skill_body("hull-internals")
            .unwrap()
            .contains(INTERNALS_GUIDE_TEXT)
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
