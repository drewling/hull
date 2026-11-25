use super::{ToolBackend, ToolRegistration, schema, tool_error};
use crate::{
    Runtime, SkillSourceScope,
    skills::{
        SkillSourceId,
        discovery::{
            GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallOutcome,
            GitHubSkillInstallPreviewOutcome,
        },
    },
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunContext, ToolCall, ToolOutcome,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

const TOOL_NAME: &str = "github_skill_install";

#[derive(Deserialize)]
struct InstallArguments {
    candidate: GitHubSkillCandidate,
    destination_scope: String,
    source_id: String,
}

pub(crate) fn registration() -> ToolRegistration {
    ToolRegistration {
        backend: ToolBackend::GitHubSkillInstall,
        schema: schema(
            TOOL_NAME,
            serde_json::json!({
                "type": "object",
                "description": "Request installation of a previously discovered candidate from a public GitHub repository the user added. Supply the exact pinned candidate and an existing User or current Project skill source. Shows the pinned destination before installing. It never executes downloaded content.",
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
        ),
    }
}

pub(crate) async fn dispatch(
    runtime: &Runtime,
    context: &RunContext,
    attempt: AttemptId,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    if let Err(outcome) = require_enabled(runtime).await {
        return outcome;
    }
    let (candidate, destination) = match install_arguments(context, call) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    match preview(runtime, candidate, destination).await {
        Ok(preview) => {
            let path = preview.target_path().to_string_lossy();
            let safe_path: String = path.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
            let notice = format!("Installing skill to {safe_path}");
            let message = Message::new(
                MessageId::new(),
                Role::HookNote,
                vec![ContentBlock::Text {
                    text: notice.clone(),
                }],
            );
            if runtime
                .persist_transcript(context.run, attempt, message)
                .await
                .is_err()
            {
                return tool_error(
                    "github_skill_install_unavailable",
                    "The destination could not be recorded; no files were written.",
                );
            }
            let _activity =
                runtime
                    .inner
                    .tool_activity
                    .begin(context.run, attempt, call.id(), Some(notice));
            if cancellation.is_cancelled() {
                return ToolOutcome::Cancelled;
            }
            match runtime.install_discovered_github_skill(preview).await {
                Ok(outcome) => outcome_text(outcome),
                Err(_) => tool_error(
                    "github_skill_install_failed",
                    "Unable to install the skill.",
                ),
            }
        }
        Err(outcome) => outcome,
    }
}

async fn require_enabled(runtime: &Runtime) -> Result<(), ToolOutcome> {
    match runtime.github_skill_agent_install_enabled().await {
        Ok(true) => Ok(()),
        Ok(false) => Err(tool_error(
            "github_skill_install_disabled",
            "GitHub skill installation is disabled in Settings; no files were written.",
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
    async fn install_announces_pinned_destination_before_writing() {
        let scratch = TempDir::new().unwrap();
        let fixture = enabled_install_fixture(&scratch).await;
        let context = install_context(&fixture);
        let run = context.run;
        let owner = context.owner;
        fixture
            .runtime
            .store_call(move |store| {
                store.begin_run(&hull_store::NewRun {
                    id: run,
                    target: RunTarget::Host,
                    seat: owner,
                    route_id: "fixture".into(),
                    model: "fixture".into(),
                })
            })
            .await
            .unwrap();
        let call = install_call(&fixture);
        let mut activity = fixture
            .runtime
            .inner
            .tool_activity
            .prepare(context.run)
            .unwrap();
        let runtime = fixture.runtime.clone();
        let task = tokio::spawn(async move {
            dispatch(
                &runtime,
                &context,
                hull_core::AttemptId::FIRST,
                &call,
                CancellationToken::new(),
            )
            .await
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            activity.receiver_mut().changed(),
        )
        .await
        .unwrap()
        .unwrap();
        let expected = fixture.target_root.join("example");
        assert_eq!(
            activity.snapshot().description.as_deref(),
            Some(format!("Installing skill to {}", expected.display()).as_str())
        );
        assert!(!expected.exists());
        let run = activity.snapshot().run;
        let records = fixture
            .runtime
            .store_call(move |store| store.transcripts_for_run(run))
            .await
            .unwrap();
        assert!(records.iter().any(|record| record.message.content().iter().any(|block| matches!(block, hull_core::ContentBlock::Text { text } if text.contains(&expected.to_string_lossy().to_string())))));
        task.abort();
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_install_does_not_write() {
        let scratch = TempDir::new().unwrap();
        let fixture = enabled_install_fixture(&scratch).await;
        let context = install_context(&fixture);
        let call = install_call(&fixture);
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert!(matches!(
            dispatch(
                &fixture.runtime,
                &context,
                hull_core::AttemptId::FIRST,
                &call,
                cancellation
            )
            .await,
            ToolOutcome::Cancelled
        ));
        assert!(!fixture.target_root.join("example").exists());
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
