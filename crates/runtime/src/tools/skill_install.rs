use super::{schema as tool_schema, tool_error, tool_success as success};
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

pub(crate) fn schema() -> hull_core::ToolSchema {
    tool_schema(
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
    )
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
            let Some(path) = preview.target_path().to_str().filter(|path| {
                !path.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            }) else {
                return tool_error(
                    "github_skill_install_unavailable",
                    "The destination could not be shown safely; no files were written.",
                );
            };
            let notice = format!("Installing skill to {path}");
            let Some(presentation) = runtime
                .inner
                .tool_activity
                .present_skill_install(context.run, notice.clone(), &cancellation)
                .await
            else {
                return if cancellation.is_cancelled() {
                    ToolOutcome::Cancelled
                } else {
                    tool_error(
                        "github_skill_install_unavailable",
                        "The destination could not be shown; no files were written.",
                    )
                };
            };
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
            if presentation.is_revoked() {
                return tool_error(
                    "github_skill_install_unavailable",
                    "The destination could not be shown; no files were written.",
                );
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

#[cfg(test)]
mod tests;
