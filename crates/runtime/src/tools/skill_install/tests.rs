use super::{TOOL_NAME, dispatch};
use crate::skills::discovery::{GitHubSkillCandidate, GitHubSkillRepositoryId};
use crate::{Runtime, ShutdownMode, SkillSourceScope};
use hull_core::{
    ProjectId, RunContext, RunId, RunTarget, TaskId, ToolCall, ToolCallId, ToolOutcome,
};
use hull_providers::Route;
use hull_store::Store;
use std::fs;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct InstallFixture {
    runtime: Runtime,
    project: ProjectId,
    target_root: std::path::PathBuf,
    source_id: crate::skills::SkillSourceId,
    candidate: GitHubSkillCandidate,
}

async fn enabled_install_fixture(scratch: &TempDir) -> InstallFixture {
    let project_root = scratch.path().join("project");
    fs::create_dir_all(project_root.join(".agents/skills")).unwrap();
    let project_root = fs::canonicalize(project_root).unwrap();
    let target_root = project_root.join(".agents/skills");
    let runtime = Runtime::new(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        Vec::<Route>::new(),
        Vec::new(),
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Install test".to_owned(), project_root)
        .await
        .unwrap();
    runtime
        .add_github_skill_repository("owner/repository".to_owned())
        .await
        .unwrap();
    runtime
        .set_github_skill_agent_install_enabled(true)
        .await
        .unwrap();
    let destination = runtime
        .skill_management_snapshot(Some(project))
        .await
        .unwrap()
        .sources
        .into_iter()
        .find(|source| {
            source.scope == Some(SkillSourceScope::Project(project))
                && source.path.as_deref() == Some(target_root.as_path())
        })
        .unwrap();
    InstallFixture {
        runtime,
        project,
        target_root,
        source_id: destination.id,
        candidate: GitHubSkillCandidate {
            repository: GitHubSkillRepositoryId {
                owner: "owner".to_owned(),
                repo: "repository".to_owned(),
            },
            commit_sha: "a".repeat(40),
            tree_sha: "b".repeat(40),
            directory_tree_sha: "c".repeat(40),
            skill_path: "skills/example".to_owned(),
            skill_blob_sha: "d".repeat(40),
            name: "example".to_owned(),
            description: "A fixture candidate".to_owned(),
            file_count: 1,
            total_bytes: 24,
        },
    }
}

fn install_context(fixture: &InstallFixture) -> RunContext {
    RunContext {
        run: RunId::new(),
        owner: fixture.runtime.hull_seat_id(),
        target: RunTarget::Project {
            project: fixture.project,
            task: TaskId::new(),
        },
    }
}

fn install_call(fixture: &InstallFixture) -> ToolCall {
    ToolCall::new(
        ToolCallId::new(),
        TOOL_NAME,
        serde_json::json!({
            "candidate": fixture.candidate.identity(),
            "destination_scope": "project",
            "source_id": fixture.source_id.0
        }),
    )
    .unwrap()
}

fn remember_candidate(fixture: &InstallFixture) {
    fixture
        .runtime
        .inner
        .discovered_github_skills
        .write()
        .unwrap()
        .insert(fixture.candidate.identity(), fixture.candidate.clone());
}

#[tokio::test]
async fn disabled_install_tool_rejects_dispatch_without_emitting_a_request() {
    let scratch = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(scratch.path().join("hull.sqlite")).unwrap(),
        scratch.path().join("artifacts"),
        Vec::<Route>::new(),
        Vec::new(),
    )
    .unwrap();
    let context = RunContext {
        run: RunId::new(),
        owner: runtime.hull_seat_id(),
        target: RunTarget::Host,
    };
    let call = ToolCall::new(ToolCallId::new(), TOOL_NAME, serde_json::json!({})).unwrap();
    let outcome = dispatch(
        &runtime,
        &context,
        hull_core::AttemptId::FIRST,
        &call,
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        outcome,
        ToolOutcome::Error { ref code, .. } if code == "github_skill_install_disabled"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn deceptive_destination_is_rejected_without_writing() {
    let scratch = tempfile::Builder::new()
        .prefix("hull-\u{202e}")
        .tempdir()
        .unwrap();
    let fixture = enabled_install_fixture(&scratch).await;
    remember_candidate(&fixture);
    let context = install_context(&fixture);
    let call = install_call(&fixture);
    let outcome = dispatch(
        &fixture.runtime,
        &context,
        hull_core::AttemptId::FIRST,
        &call,
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(outcome, ToolOutcome::Error { ref code, ref message, .. }
        if code == "github_skill_install_unavailable" && message.contains("shown"))
    );
    assert!(!fixture.target_root.join("example").exists());
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
