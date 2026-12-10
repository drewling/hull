use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Notify;

struct Fixture {
    _scratch: tempfile::TempDir,
    settings: PathBuf,
    runtime: Runtime,
    started: Arc<Notify>,
    release: Arc<Notify>,
    project: ProjectId,
    seat: SeatId,
    route: RouteId,
}

async fn fixture() -> Fixture {
    let scratch = tempfile::tempdir().unwrap();
    let project_root = scratch.path().join("project");
    let data = scratch.path().join("data");
    let home = scratch.path().join("home");
    std::fs::create_dir_all(project_root.join(".claude")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(project_root.join("hello.txt"), "hello").unwrap();
    let settings = project_root.join(".claude/settings.json");
    std::fs::write(&settings, "{").unwrap();
    std::fs::write(data.join("hooks.json"), serde_json::to_vec(&serde_json::json!({
        "hooks": {"PostToolUse": [{"matcher":"project.read_file", "hooks":[{"type":"command", "command":"exit 1"}]}]}
    })).unwrap()).unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "first",
                "project.read_file",
                serde_json::json!({"path":"hello.txt"}),
            ),
            tool_turn(
                "second",
                "project.read_file",
                serde_json::json!({"path":"hello.txt"}),
            ),
            tool_turn(
                "third",
                "project.read_file",
                serde_json::json!({"path":"hello.txt"}),
            ),
            text_turn("done"),
            text_turn("done again"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let route = RouteId::from("scripted");
    let provider_id = ProviderId::from("scripted");
    let environment = hull_runtime::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), home.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::open_with_tools(
        &data,
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "test",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_file_read(project, &project_root)],
        Some(environment),
    )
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
        settings,
        runtime,
        started,
        release,
        project,
        seat,
        route,
    }
}

async fn start_turn(
    fixture: &Fixture,
    run: RunId,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    let task = TaskId::new();
    fixture
        .runtime
        .create_task(fixture.project, task, "Read files".into(), fixture.seat)
        .await
        .unwrap();
    let runtime = fixture.runtime.clone();
    let (project, seat, route) = (fixture.project, fixture.seat, fixture.route.clone());
    tokio::spawn(async move {
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run,
                    work: Some((Scope::of_project(project), task)),
                    route,
                    max_output_tokens: Some(128),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Read files".into(),
                    }],
                )],
                None,
            )
            .await
    })
}

async fn release_next(fixture: &Fixture) {
    tokio::time::timeout(Duration::from_secs(10), fixture.started.notified())
        .await
        .unwrap();
    fixture.release.notify_one();
}

async fn transcript(fixture: &Fixture, run: RunId) -> Vec<String> {
    fixture
        .runtime
        .transcript_page(Some(fixture.project), run, None, 100, 65536)
        .await
        .unwrap()
        .blocks
        .into_iter()
        .flat_map(|block| block.message.content().to_vec())
        .filter_map(|block| match block {
            ContentBlock::Text { text } if text.contains("diagnostic from") => Some(text),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn changed_hook_config_warnings_are_not_repeated_and_failures_remain_visible() {
    let fixture = fixture().await;
    let run = RunId::new();
    let turn = start_turn(&fixture, run).await;
    release_next(&fixture).await;
    tokio::time::timeout(Duration::from_secs(10), fixture.started.notified())
        .await
        .unwrap();
    std::fs::write(&fixture.settings, "{}").unwrap();
    fixture.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), fixture.started.notified())
        .await
        .unwrap();
    std::fs::write(&fixture.settings, "{").unwrap();
    fixture.release.notify_one();
    release_next(&fixture).await;
    tokio::time::timeout(Duration::from_secs(10), turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let texts = transcript(&fixture, run).await;
    let warnings: Vec<_> = texts
        .iter()
        .filter_map(|text| {
            if text.contains("hook configuration is not valid JSON") {
                Some("invalid JSON")
            } else if text.contains("hook configuration must contain a hooks object") {
                Some("missing hooks")
            } else {
                None
            }
        })
        .collect();
    assert_eq!(warnings, ["invalid JSON", "missing hooks", "invalid JSON"]);
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.contains("hook process did not exit successfully"))
            .count(),
        3
    );
    let second = RunId::new();
    let second_turn = start_turn(&fixture, second).await;
    release_next(&fixture).await;
    tokio::time::timeout(Duration::from_secs(10), second_turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        transcript(&fixture, second)
            .await
            .iter()
            .filter(|text| text.contains("hook configuration is not valid JSON"))
            .count(),
        1,
        "a new run must report the unresolved warning again"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn settings_lists_loaded_hooks_with_skipped_duplicates_and_invalid_files() {
    use hull_runtime::{HookEvent, HookIssue, HookSource};
    let fixture = fixture().await;
    let project_root = fixture.settings.parent().unwrap().parent().unwrap();
    std::fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&serde_json::json!({"hooks": {
            "PostToolUse": [{"matcher":"project.read_file", "hooks":[{"type":"command", "command":"exit 1"}]}],
            "Stop": [{"hooks":[{"type":"command", "command":"true", "timeout": 120}, {"type":"prompt"}]}]
        }}))
        .unwrap(),
    )
    .unwrap();

    let hooks = fixture
        .runtime
        .project_hooks(fixture.project)
        .await
        .unwrap();

    let loaded: Vec<_> = hooks
        .handlers
        .iter()
        .map(|hook| {
            (
                hook.event,
                hook.command.as_str(),
                hook.source,
                hook.timeout.as_secs(),
                hook.skipped_duplicates.clone(),
            )
        })
        .collect();
    assert_eq!(
        loaded,
        [
            (
                HookEvent::PostToolUse,
                "exit 1",
                HookSource::UserHooks,
                60,
                vec![HookSource::ProjectHooks]
            ),
            (
                HookEvent::Stop,
                "true",
                HookSource::ProjectHooks,
                120,
                vec![]
            ),
        ]
    );
    let problems: Vec<_> = hooks
        .diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.source, diagnostic.issue))
        .collect();
    assert_eq!(
        problems,
        [
            (
                HookSource::ProjectHooks,
                HookIssue::Entry("unsupported non-command hook handler was ignored")
            ),
            (HookSource::ProjectClaudeSettings, HookIssue::InvalidJson),
        ]
    );
    let present: Vec<_> = hooks
        .files
        .iter()
        .filter(|file| file.exists)
        .map(|file| file.source)
        .collect();
    assert_eq!(
        present,
        [
            HookSource::UserHooks,
            HookSource::ProjectHooks,
            HookSource::ProjectClaudeSettings
        ]
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
