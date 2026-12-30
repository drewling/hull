use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use hull_runtime::{
    Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use std::sync::Arc;

const SECRET_BYTES: &[u8] = b"raw-file-bytes-marker";

struct Fixture {
    _scratch: tempfile::TempDir,
    log: std::path::PathBuf,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    project: ProjectId,
    seat: SeatId,
}

async fn fixture(hook: &str) -> Fixture {
    let scratch = tempfile::tempdir().unwrap();
    let project_root = scratch.path().join("project");
    let data = scratch.path().join("data");
    let home = scratch.path().join("home");
    for directory in [&project_root, &data, &home] {
        std::fs::create_dir_all(directory).unwrap();
    }
    let log = scratch.path().join("prompts.log");
    let command = if cfg!(windows) {
        format!(
            r#"[IO.File]::AppendAllText('{}', [Console]::In.ReadToEnd() + "`n"); {hook}"#,
            log.display()
        )
    } else {
        format!(
            "cat >> '{}'; echo >> '{}'; {hook}",
            log.display(),
            log.display()
        )
    };
    std::fs::write(
        data.join("hooks.json"),
        serde_json::to_vec(&serde_json::json!({
            "hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": command}]}]}
        }))
        .unwrap(),
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("one"),
        text_turn("two"),
    ]));
    let route = RouteId::from("scripted");
    let environment = crate::shell_fixture::environment(&home).await.unwrap();
    let (project, seat) = (ProjectId::new(), SeatId::new());
    let (routes, providers) = crate::scripted_registry(route, "scripted", "test", provider.clone());
    let runtime = Runtime::open_with_tools(&data, routes, providers, Vec::new(), Some(environment))
        .await
        .unwrap();
    runtime
        .create_project(project, "Project".into(), project_root)
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
        .register_host_project_context(&data, project)
        .await
        .unwrap();
    Fixture {
        _scratch: scratch,
        log,
        runtime,
        provider,
        project,
        seat,
    }
}

async fn submit(fixture: &Fixture, blocks: Vec<ContentBlock>) -> Result<(), String> {
    let task = TaskId::new();
    fixture
        .runtime
        .create_task(fixture.project, task, "Work".into(), fixture.seat)
        .await
        .unwrap();
    fixture
        .runtime
        .generate(
            fixture.seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(fixture.project), task)),
                max_output_tokens: Some(128),
            },
            RouteId::from("scripted"),
            vec![Message::new(MessageId::new(), Role::User, blocks)],
            None,
        )
        .await
        .map_err(|error| error.to_string())
}

fn text(value: &str) -> ContentBlock {
    ContentBlock::Text { text: value.into() }
}

async fn file(fixture: &Fixture) -> ContentBlock {
    ContentBlock::File {
        artifact: fixture
            .runtime
            .write_file_attachment(SECRET_BYTES.to_vec())
            .await
            .unwrap(),
        name: "notes.txt".into(),
    }
}

fn logged_prompts(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(&fixture.log)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn file_only_submission_runs_the_prompt_hook_once_for_that_submission() {
    let fixture = fixture("exit 0").await;
    submit(&fixture, vec![text("older prompt")]).await.unwrap();
    let attachment = file(&fixture).await;
    submit(&fixture, vec![attachment]).await.unwrap();

    let prompts = logged_prompts(&fixture);
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert!(prompts[0].contains("older prompt"));
    assert!(prompts[1].contains("[file attachment: notes.txt]"));
    assert!(!prompts[1].contains("older prompt"));
    assert!(
        !prompts[1].contains(&"a".repeat(64)),
        "no artifact data reaches hooks"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn prompt_hook_veto_stops_a_file_only_submission_before_the_model() {
    let fixture = fixture("exit 2").await;
    let attachment = file(&fixture).await;
    let _blocked = submit(&fixture, vec![attachment]).await;

    assert_eq!(logged_prompts(&fixture).len(), 1);
    fixture
        .provider
        .requests(|requests| assert!(requests.is_empty()));
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
