use super::*;
use std::path::Path;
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

async fn own_instructions(runtime: &Runtime) -> crate::Prompt {
    let prompts = runtime.prompts().await.unwrap().listed;
    prompts
        .into_iter()
        .find(|prompt| prompt.id == crate::PromptId::Instructions)
        .unwrap()
}

/// System blocks of the most recent provider request, in order.
fn last_system_blocks(provider: &ScriptedProvider) -> Vec<String> {
    provider.requests(|requests| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// System text of the most recent provider request.
fn last_system_text(provider: &ScriptedProvider) -> String {
    last_system_blocks(provider).join("\n")
}

#[tokio::test]
async fn edited_instructions_reach_the_next_run_and_survive_reopen() {
    let data = canonical_tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        durable_answer(),
        durable_answer(),
        durable_answer(),
        durable_answer(),
    ]));
    let runtime = test_runtime_with(data.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;

    let initial = own_instructions(&runtime).await;
    assert_eq!(initial.edited, None);
    runtime
        .set_seat_role_prompt(project, seat, Some("ROLE-ALPHA".into()))
        .await
        .unwrap();
    let saved = runtime
        .save_prompt(
            crate::PromptId::Instructions,
            "GLOBAL-BETA".into(),
            initial.revision.clone(),
        )
        .await
        .unwrap();
    assert_eq!(saved.edited.as_deref(), Some("GLOBAL-BETA"));
    run_once(&runtime, project, seat).await;
    let system = last_system_text(&provider);
    assert!(system.contains("ROLE-ALPHA") && system.contains("GLOBAL-BETA"));

    let preview = runtime.prompt_context(Some(project), seat).await.unwrap();
    assert!(preview.combined_prompt.contains("ROLE-ALPHA"));
    for layer in &preview.layers {
        assert!(system.contains(&layer.content), "missing {:?}", layer.kind);
    }
    assert!(preview.layers.iter().any(|layer| {
        layer.kind == crate::PromptLayerKind::GlobalInstructions
            && layer.source.as_deref() == Some(saved.path.as_path())
    }));

    // A stale revision is rejected and leaves the file alone.
    let stale = runtime
        .save_prompt(
            crate::PromptId::Instructions,
            "LOST".into(),
            initial.revision,
        )
        .await;
    assert!(matches!(stale, Err(RuntimeError::HullInstructionsChanged)));
    assert_eq!(
        own_instructions(&runtime).await.edited.as_deref(),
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
    let current = own_instructions(&runtime).await;
    let cleared = runtime
        .save_prompt(
            crate::PromptId::Instructions,
            "  \n".into(),
            current.revision,
        )
        .await
        .unwrap();
    assert_eq!(cleared.edited, None);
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
    let revision = own_instructions(&runtime).await.revision;
    let oversized = "x".repeat(crate::prompt_context::MAX_INSTRUCTION_BYTES + 1);
    assert!(matches!(
        runtime
            .save_prompt(crate::PromptId::Instructions, oversized, revision)
            .await,
        Err(RuntimeError::HullInstructionsTooLarge)
    ));
    // A file edited outside Hull is read as far as it can be, and a blank one is no edit.
    let path = data.path().join("prompts/seat.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for (bytes, edited) in [(&b"bad \xff"[..], Some("bad \u{fffd}")), (b" \n", None)] {
        std::fs::write(&path, bytes).unwrap();
        let listed = runtime.prompts().await.unwrap().listed;
        let seat = listed.iter().find(|item| item.path == path).unwrap();
        assert_eq!(seat.edited.as_deref(), edited);
        assert_eq!(
            runtime.prompt_text(seat.id).await.unwrap(),
            edited.unwrap_or(seat.default)
        );
    }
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
    let prompts = [system.as_str(), crate::PromptId::HullChat.shipped()];
    // The skill index is how an agent learns of a guide.
    let index = guides.model_index();
    for name in ["hull-app", "hull-internals"] {
        assert!(index.contains(name), "{index}");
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

#[tokio::test]
async fn every_block_a_fresh_seat_receives_is_listed_editable_and_resettable() {
    use crate::PromptId;
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        durable_answer(),
        durable_answer(),
        durable_answer(),
    ]));
    let skills = vec![ToolRegistration::skill(data.path().join("home"))];
    let runtime = test_runtime_with_tools(data.path(), provider.clone(), skills);
    let (project, task) = (ProjectId::new(), TaskId::new());
    create_project_and_task(&runtime, project, SeatId::new(), task).await;
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    runtime
        .set_seat_role_prompt(project, lead, Some("ROLE".into()))
        .await
        .unwrap();

    run_once(&runtime, project, lead).await;
    let sent = last_system_blocks(&provider);
    let preview = runtime.prompt_context(Some(project), lead).await.unwrap();
    let listed = runtime.prompts().await.unwrap().listed;
    let previewed: Vec<_> = preview
        .layers
        .iter()
        .map(|layer| layer.content.clone())
        .collect();
    assert_eq!(sent, previewed);
    for layer in &preview.layers {
        let Some(id) = layer.prompt else {
            // Hull writes these from the seat, its skills and its folder.
            assert!(
                matches!(
                    layer.kind,
                    crate::PromptLayerKind::SeatRole
                        | crate::PromptLayerKind::Skills
                        | crate::PromptLayerKind::Environment
                ),
                "{layer:?}"
            );
            continue;
        };
        let prompt = listed.iter().find(|prompt| prompt.id == id).unwrap();
        assert!(layer.content.contains(prompt.text().trim_end()), "{id:?}");
    }

    let edited = [PromptId::Seat, PromptId::ProjectLead];
    for (number, id) in edited.into_iter().enumerate() {
        let prompt = listed.iter().find(|prompt| prompt.id == id).unwrap();
        let saved = runtime
            .save_prompt(id, format!("EDITED-{number}"), prompt.revision.clone())
            .await
            .unwrap();
        assert_eq!(saved.text(), format!("EDITED-{number}"));
    }
    run_once(&runtime, project, lead).await;
    let system = last_system_text(&provider);
    for number in 0..edited.len() {
        assert!(system.contains(&format!("EDITED-{number}")), "{number}");
    }

    // Saving the shipped text back, or nothing, removes the edit so updates apply again.
    for id in edited {
        let current = runtime.prompts().await.unwrap().listed;
        let prompt = current.iter().find(|prompt| prompt.id == id).unwrap();
        let text = if id == PromptId::Seat {
            prompt.default.to_owned()
        } else {
            String::new()
        };
        let reset = runtime
            .save_prompt(id, text, prompt.revision.clone())
            .await
            .unwrap();
        assert_eq!(reset.edited, None);
        assert!(!reset.path.exists());
    }
    run_once(&runtime, project, lead).await;
    let system = last_system_text(&provider);
    assert!(!system.contains("EDITED-"));
    assert!(system.contains(PromptId::Seat.shipped()));

    let guide = listed
        .iter()
        .find(|prompt| prompt.id == PromptId::TeamGuide)
        .unwrap();
    runtime
        .save_prompt(guide.id, "EDITED-GUIDE".into(), guide.revision.clone())
        .await
        .unwrap();
    assert_eq!(
        crate::skills::builtin_skill_body("hull-team", guide.path.parent().and_then(Path::parent))
            .unwrap(),
        "EDITED-GUIDE"
    );
    // An edit of a removed prompt is reported and its file left for the user.
    let retired = data.path().join("prompts/files.md");
    std::fs::write(&retired, "My file rules.").unwrap();
    let found = runtime.prompts().await.unwrap().retired;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path.file_name(), retired.file_name());
    assert_eq!(std::fs::read_to_string(&retired).unwrap(), "My file rules.");
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
