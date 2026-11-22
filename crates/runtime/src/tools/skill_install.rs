use super::{ToolBackend, ToolRegistration, schema, tool_error};
use crate::{
    Runtime, SkillSourceScope,
    skills::{
        SkillSourceId,
        discovery::{
            GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallOutcome,
            GitHubSkillInstallPreviewOutcome, GitHubSkillInstallRequest,
            GitHubSkillInstallRequestResult,
        },
    },
};
use hull_core::{ContentBlock, RunContext, ToolCall, ToolOutcome, ToolSchema};
use serde::Deserialize;
use tokio::sync::{mpsc::error::TrySendError, oneshot};
use tokio_util::sync::CancellationToken;

const TOOL_NAME: &str = "github_skill_install";

#[derive(Deserialize)]
struct InstallArguments {
    candidate: GitHubSkillCandidate,
    destination_scope: String,
    source_id: String,
}

pub(crate) fn registration() -> ToolRegistration {
    let tool_schema = tool_schema();
    ToolRegistration {
        backend: ToolBackend::GitHubSkillInstall,
        schema: tool_schema,
    }
}

fn tool_schema() -> ToolSchema {
    schema(
        TOOL_NAME,
        serde_json::json!({
            "type": "object",
            "description": "Request installation of a previously discovered candidate from a public GitHub repository the user added. Supply the exact pinned candidate and an existing User or current Project skill source. This tool does not scan repositories or write files; the App shows the Runtime-bound destination and waits for explicit confirmation.",
            "properties": {
                "candidate": {
                    "type": "object",
                    "properties": {
                        "repository": {
                            "type": "object",
                            "properties": {
                                "owner": {"type": "string", "minLength": 1, "maxLength": 39},
                                "repo": {"type": "string", "minLength": 1, "maxLength": 100}
                            },
                            "required": ["owner", "repo"],
                            "additionalProperties": false
                        },
                        "commit_sha": {"type": "string", "minLength": 40, "maxLength": 40},
                        "tree_sha": {"type": "string", "minLength": 40, "maxLength": 40},
                        "directory_tree_sha": {"type": "string", "minLength": 40, "maxLength": 40},
                        "skill_path": {"type": "string", "minLength": 1, "maxLength": 1024},
                        "skill_blob_sha": {"type": "string", "minLength": 40, "maxLength": 40},
                        "name": {"type": "string", "minLength": 1, "maxLength": 64},
                        "description": {"type": "string", "maxLength": 1048576},
                        "file_count": {"type": "integer"},
                        "total_bytes": {"type": "integer"}
                    },
                    "required": ["repository", "commit_sha", "tree_sha", "directory_tree_sha", "skill_path", "skill_blob_sha", "name", "description", "file_count", "total_bytes"],
                    "additionalProperties": false
                },
                "destination_scope": {
                    "type": "string",
                    "description": "Install into the user's current User scope or this run's Project scope.",
                    "enum": ["user", "project"]
                },
                "source_id": {"type": "string", "minLength": 1, "maxLength": 256}
            },
            "required": ["candidate", "destination_scope", "source_id"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn dispatch(
    runtime: &Runtime,
    context: &RunContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if let Err(outcome) = require_confirmation_surface(runtime).await {
        return outcome;
    }
    let (candidate, destination) = match install_arguments(context, call) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    match preview(runtime, candidate, destination).await {
        Ok(preview) => await_confirmation(runtime, preview, cancellation).await,
        Err(outcome) => outcome,
    }
}

async fn require_confirmation_surface(runtime: &Runtime) -> Result<(), ToolOutcome> {
    match runtime.github_skill_agent_install_enabled().await {
        Ok(true) if runtime.github_skill_install_consumer_attached() => Ok(()),
        Ok(false) => Err(tool_error(
            "github_skill_install_disabled",
            "GitHub skill installation is disabled in Settings; no files were written.",
        )),
        Ok(true) => Err(tool_error(
            "github_skill_install_confirmation_unavailable",
            "No App confirmation surface is attached; no files were written.",
        )),
        Err(_) => Err(tool_error(
            "github_skill_install_unavailable",
            "The GitHub skill installation setting could not be read; no files were written.",
        )),
    }
}

fn install_arguments(
    context: &RunContext,
    call: &ToolCall,
) -> Result<(GitHubSkillCandidate, GitHubSkillDestination), ToolOutcome> {
    let Ok(arguments) = serde_json::from_value::<InstallArguments>(call.arguments().clone()) else {
        return Err(tool_error(
            "invalid_tool_arguments",
            "The pinned skill candidate or destination is invalid; no files were written.",
        ));
    };
    let scope = match arguments.destination_scope.as_str() {
        "user" => SkillSourceScope::User,
        "project" => match context.project() {
            Some(project) => SkillSourceScope::Project(project),
            None => {
                return Err(tool_error(
                    "project_required",
                    "A Project skill source requires a project run; no files were written.",
                ));
            }
        },
        _ => {
            return Err(tool_error(
                "invalid_tool_arguments",
                "The destination scope is invalid; no files were written.",
            ));
        }
    };
    Ok((
        arguments.candidate,
        GitHubSkillDestination {
            scope,
            source_id: SkillSourceId(arguments.source_id),
        },
    ))
}

async fn preview(
    runtime: &Runtime,
    candidate: GitHubSkillCandidate,
    destination: GitHubSkillDestination,
) -> Result<crate::skills::discovery::GitHubSkillInstallPreview, ToolOutcome> {
    match runtime
        .preview_discovered_github_skill_install(candidate, destination)
        .await
    {
        Ok(GitHubSkillInstallPreviewOutcome::Ready(preview)) => Ok(preview),
        Ok(GitHubSkillInstallPreviewOutcome::Conflict { target_path, .. }) => {
            Err(success(format!(
                "Conflict at {}; the existing target was left unchanged.",
                target_path.display()
            )))
        }
        Ok(GitHubSkillInstallPreviewOutcome::Rejected(issue)) => Err(tool_error(
            "github_skill_install_rejected",
            format!(
                "The candidate or destination was rejected ({issue:?}); no files were written."
            ),
        )),
        Err(_) => Err(tool_error(
            "github_skill_install_preview_failed",
            "The install destination could not be checked; no files were written.",
        )),
    }
}

async fn await_confirmation(
    runtime: &Runtime,
    preview: crate::skills::discovery::GitHubSkillInstallPreview,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let (response, completion) = oneshot::channel();
    let request = GitHubSkillInstallRequest {
        id: uuid::Uuid::now_v7(),
        preview,
        response,
    };
    if matches!(
        runtime
            .inner
            .github_skill_install_requests
            .try_send(request),
        Err(TrySendError::Full(_) | TrySendError::Closed(_))
    ) {
        return tool_error(
            "github_skill_install_confirmation_unavailable",
            "The App cannot accept an install confirmation right now; no files were written.",
        );
    }
    tokio::select! {
        () = cancellation.cancelled() => ToolOutcome::Cancelled,
        result = completion => match result {
            Ok(GitHubSkillInstallRequestResult::CancelledNoWrite) => {
                success("Installation cancelled; no files were written.".to_owned())
            }
            Ok(GitHubSkillInstallRequestResult::Completed(Ok(outcome))) => outcome_text(outcome),
            Ok(GitHubSkillInstallRequestResult::Completed(Err(_))) | Err(_) => tool_error(
                "github_skill_install_unknown_outcome",
                "The install result is unknown. Inspect the displayed destination before any further request; do not retry blindly.",
            ),
        }
    }
}

fn outcome_text(outcome: GitHubSkillInstallOutcome) -> ToolOutcome {
    match outcome {
        GitHubSkillInstallOutcome::Installed {
            path,
            commit_sha,
            skill_path,
            ..
        } => success(format!(
            "Installed {skill_path} from pinned commit {commit_sha} to {}.",
            path.display()
        )),
        GitHubSkillInstallOutcome::Conflict { path } => success(format!(
            "Conflict at {}; the existing target was left unchanged.",
            path.display()
        )),
        GitHubSkillInstallOutcome::Rejected(issue) => tool_error(
            "github_skill_install_rejected",
            format!("Installation was rejected ({issue:?}); no files were written."),
        ),
    }
}

fn success(text: String) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
    }
}

#[cfg(test)]
mod tests {
    use super::{TOOL_NAME, dispatch};
    use crate::skills::discovery::{
        GitHubSkillCandidate, GitHubSkillInstallRequestResult, GitHubSkillRepositoryId,
    };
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
                "candidate": fixture.candidate,
                "destination_scope": "project",
                "source_id": fixture.source_id.0
            }),
        )
        .unwrap()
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
        let outcome = dispatch(&runtime, &context, &call, CancellationToken::new()).await;
        assert!(matches!(
            outcome,
            ToolOutcome::Error { ref code, .. } if code == "github_skill_install_disabled"
        ));
        let mut requests = runtime.take_github_skill_install_requests().unwrap();
        assert!(requests.try_recv().is_err());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn request_preview_is_bound_and_app_cancel_does_not_write() {
        let scratch = TempDir::new().unwrap();
        let fixture = enabled_install_fixture(&scratch).await;
        let mut requests = fixture
            .runtime
            .take_github_skill_install_requests()
            .unwrap();
        let context = install_context(&fixture);
        let call = install_call(&fixture);
        let task_runtime = fixture.runtime.clone();
        let task = tokio::spawn(async move {
            dispatch(&task_runtime, &context, &call, CancellationToken::new()).await
        });
        let Some(request) = requests.recv().await else {
            panic!("the enabled install request must reach the App receiver");
        };
        assert_eq!(request.preview.candidate(), &fixture.candidate);
        assert_eq!(
            request.preview.destination().scope,
            SkillSourceScope::Project(fixture.project)
        );
        assert!(
            request
                .preview
                .target_path()
                .starts_with(&fixture.target_root)
        );
        assert!(!request.preview.target_path().exists());
        assert!(
            request
                .response
                .send(GitHubSkillInstallRequestResult::CancelledNoWrite)
                .is_ok()
        );
        assert!(matches!(task.await.unwrap(), ToolOutcome::Success { .. }));
        assert!(!request.preview.target_path().exists());
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn lost_app_response_reports_unknown_without_replaying_the_request() {
        let scratch = TempDir::new().unwrap();
        let fixture = enabled_install_fixture(&scratch).await;
        let mut requests = fixture
            .runtime
            .take_github_skill_install_requests()
            .unwrap();
        let context = install_context(&fixture);
        let call = install_call(&fixture);
        let task_runtime = fixture.runtime.clone();
        let task = tokio::spawn(async move {
            dispatch(&task_runtime, &context, &call, CancellationToken::new()).await
        });
        let Some(request) = requests.recv().await else {
            panic!("the enabled install request must reach the App receiver");
        };
        let target = request.preview.target_path().to_path_buf();
        drop(request);

        let outcome = task.await.unwrap();
        assert!(matches!(
            outcome,
            ToolOutcome::Error { ref code, ref message }
                if code == "github_skill_install_unknown_outcome"
                    && message.contains("do not retry blindly")
        ));
        assert!(!target.exists());
        assert!(requests.try_recv().is_err());
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_before_confirmation_does_not_emit_a_request() {
        let scratch = TempDir::new().unwrap();
        let fixture = enabled_install_fixture(&scratch).await;
        let mut requests = fixture
            .runtime
            .take_github_skill_install_requests()
            .unwrap();
        let context = install_context(&fixture);
        let call = install_call(&fixture);
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert!(matches!(
            dispatch(&fixture.runtime, &context, &call, cancellation).await,
            ToolOutcome::Cancelled
        ));
        assert!(requests.try_recv().is_err());
        assert!(!fixture.target_root.join("example").exists());
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
