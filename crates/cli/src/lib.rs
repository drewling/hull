//! Headless command surface over the public Runtime facade.

use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath, Role,
    RunId, Scope, SeatId, SeatModelRoute, SeatModelTarget, SourceRevision, TaskId, Timestamp,
};
use hull_runtime::ProviderEffort;
use hull_runtime::{ProviderRequestDefaults, SeatTurnLimit, auth::AuthProvider};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fmt,
    path::{Path, PathBuf},
};

use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use tokio_util::sync::CancellationToken;

const ROSTER_LIMIT: usize = 500;
const PROJECT_LIST_LIMIT: usize = 500;
const TRANSCRIPT_PAGE_LIMIT: usize = 100;
const TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;
const STORE_COORDINATOR_BUSY_MESSAGE: &str =
    "another Hull is using this store\nclose the other Hull or run with another --data-dir";

#[derive(Debug)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for CliError {}

impl From<hull_runtime::RuntimeError> for CliError {
    fn from(error: hull_runtime::RuntimeError) -> Self {
        Self(error.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CliRequest {
    pub json: bool,
    pub command: CliCommand,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PipeOutputFormat {
    Text,
    StreamJson,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthCommand {
    Login {
        provider: AuthProvider,
        route: Option<String>,
        import_claude_code: bool,
    },
    Status {
        check: bool,
    },
    Logout {
        provider: AuthProvider,
        route: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum CliCommand {
    Pipe {
        prompt: Option<String>,
        output_format: PipeOutputFormat,
        verbose: bool,
    },
    Run {
        idle_after_seconds: Option<u64>,
    },
    Status,
    Seats,
    SeatTranscript {
        seat: String,
        cursor: Option<hull_core::TranscriptCursor>,
    },
    SeatSend {
        seat: String,
        text: String,
        route: Option<String>,
        source: Option<PathBuf>,
        effort: Option<ProviderEffort>,
        max_output_tokens: Option<u32>,
    },
    SeatTurnLimit {
        seat: String,
        limit: Option<SeatTurnLimit>,
    },
    Projects,
    WorkCreate {
        seat: Option<String>,
        project: Option<String>,
        prompt: String,
    },
    WorkList {
        project: Option<String>,
    },
    WorkAccept {
        task: String,
        project: Option<String>,
    },
    WorkStatus {
        task: String,
        project: Option<String>,
    },
    Inbox,
    InboxAnswer {
        decision: String,
        option: String,
        response: Option<String>,
    },
    VoiceInstall,
    Auth(AuthCommand),
}

mod args;
pub use args::{ParseError, parse_args};
mod compact;
mod help;
pub use help::{is_help_request, open_help_runtime};
mod init;
pub use init::is_init_request;
mod inbox;
mod runtime_setup;
use runtime_setup::load_or_create_project_id;
pub use runtime_setup::{default_data_dir, open_runtime, open_runtime_for_work_create};
#[cfg(test)]
use std::{env, fs};
/// Recognizes the reserved seat-scoped `/undo` operation, including malformed argument forms.
#[must_use]
pub fn is_undo_request(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/undo")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

mod headless_keychain;
mod pipe;
#[cfg(test)]
mod pipe_foreground_tests;
mod seat_send;
pub use headless_keychain::{HeadlessKeychainGuard, suppress_keychain_prompts};
#[cfg(test)]
use pipe::usage_delta;
pub use pipe::{
    PipeRunLock, render_output, render_stream_event, resolve_pipe_input, run_foreground,
    run_pipe_prompt,
};
#[cfg(test)]
use seat_send::message_for_send;
use seat_send::send;
mod transcript;
mod work;

/// Executes a request against the same Runtime methods available to the desktop app.
///
/// # Errors
/// Returns an error when Runtime cannot load or submit the requested operation.
pub async fn execute(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    command: &CliCommand,
) -> Result<Value, CliError> {
    execute_with_cancellation(
        runtime,
        project,
        artifact_root,
        command,
        CancellationToken::new(),
    )
    .await
}

/// Executes a CLI request with cancellation-aware transcript and mission-history reads.
///
/// # Errors
/// Returns an error when Runtime cannot load or submit the requested operation.
pub async fn execute_with_cancellation(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    command: &CliCommand,
    cancellation: CancellationToken,
) -> Result<Value, CliError> {
    match command {
        CliCommand::VoiceInstall | CliCommand::Auth(_) => Err(CliError(
            "voice install and auth must run through the standalone CLI entrypoint".into(),
        )),
        CliCommand::Pipe { .. } => Err(CliError(
            "pipe mode requires the foreground command runner".into(),
        )),
        CliCommand::Run { .. } => Err(CliError(
            "run requires the foreground command runner".into(),
        )),
        CliCommand::Status => status(runtime, project).await,
        CliCommand::Seats => {
            let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
            serde_json::to_value(snapshot).map_err(|error| json_error(&error))
        }
        CliCommand::SeatTranscript { seat, cursor } => {
            transcript::transcript(runtime, project, seat, *cursor, cancellation).await
        }
        CliCommand::SeatSend {
            seat,
            text,
            route,
            source,
            effort,
            max_output_tokens,
        } => {
            Box::pin(send(
                runtime,
                project,
                artifact_root,
                seat,
                text,
                route.as_deref(),
                source.as_deref(),
                *effort,
                *max_output_tokens,
            ))
            .await
        }
        CliCommand::SeatTurnLimit { seat, limit } => {
            set_seat_turn_limit(runtime, project, seat, *limit).await
        }
        CliCommand::Projects => {
            let page = runtime.list_projects(0, PROJECT_LIST_LIMIT).await?;
            serde_json::to_value(page).map_err(|error| json_error(&error))
        }
        CliCommand::WorkCreate {
            seat,
            project: selected,
            prompt,
        } => {
            Box::pin(work::work_create(
                runtime,
                project,
                selected.as_deref(),
                seat.as_deref(),
                prompt,
                artifact_root,
            ))
            .await
        }
        CliCommand::WorkList { project: selected } => {
            work::work_list(runtime, project, selected.as_deref()).await
        }
        CliCommand::WorkAccept {
            task,
            project: selected,
        } => work::work_accept(runtime, project, selected.as_deref(), task).await,
        CliCommand::WorkStatus {
            task,
            project: selected,
        } => work::work_status(runtime, project, selected.as_deref(), task).await,
        CliCommand::Inbox => inbox::inbox(runtime, project).await,
        CliCommand::InboxAnswer {
            decision,
            option,
            response,
        } => {
            Box::pin(inbox::answer_inbox(
                runtime,
                project,
                decision,
                option,
                response.as_deref(),
            ))
            .await
        }
    }
}

async fn load_host_routes(data_dir: &Path) -> Result<hull_runtime::HostProviderRoutes, CliError> {
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || hull_runtime::load_host_provider_routes(&data_dir))
        .await
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))
}

async fn status(runtime: &Runtime, project: ProjectId) -> Result<Value, CliError> {
    let snapshot = runtime.snapshot(project).await?;
    let seats = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), ROSTER_LIMIT)
        .await?;
    Ok(json!({
        "project": project,
        "event_cursor": snapshot.cursor,
        "tasks": snapshot
            .tasks
            .iter()
            .filter(|task| task.state != hull_runtime::TaskState::Completed && task.state != hull_runtime::TaskState::Cancelled)
            .count(),
        "seats": seats.seats.len(),
        "running_seats": seats.seats.iter().filter(|seat| seat.execution == hull_core::ExecutionState::Running).count(),
        "due_wakes": wakes.len(),
    }))
}

async fn undo(runtime: &Runtime, project: ProjectId, seat: &str) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    runtime
        .project_seat(project, seat)
        .await
        .map_err(project_seat_cli_error)?;
    let result = runtime.undo_latest_project_turn(project, seat).await?;
    serde_json::to_value(result).map_err(|error| json_error(&error))
}

async fn set_seat_turn_limit(
    runtime: &Runtime,
    project: ProjectId,
    seat: &str,
    limit: Option<SeatTurnLimit>,
) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    runtime
        .project_seat(project, seat)
        .await
        .map_err(project_seat_cli_error)?;
    if let Some(limit) = limit {
        runtime.set_seat_turn_limit(seat, limit).await?;
    } else {
        runtime.clear_seat_turn_limit(seat).await?;
    }
    let effective = runtime.seat_turn_limit(seat).await?;
    let setting = match effective {
        Some(SeatTurnLimit::Limited(rounds)) => json!({ "mode": "limited", "rounds": rounds }),
        Some(SeatTurnLimit::Unlimited) => json!({ "mode": "unlimited" }),
        None => json!({ "mode": "default" }),
    };
    Ok(json!({ "seat": seat, "turn_limit": setting }))
}

fn project_seat_cli_error(error: hull_runtime::RuntimeError) -> CliError {
    match error {
        hull_runtime::RuntimeError::Store(hull_runtime::StoreError::SeatNotFound) => {
            CliError("seat was not found in this project".into())
        }
        error => error.into(),
    }
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str, label: &str) -> Result<T, CliError> {
    serde_json::from_value(Value::String(value.to_owned()))
        .map_err(|_| CliError(format!("invalid {label} ID")))
}

fn json_error(error: &serde_json::Error) -> CliError {
    CliError(format!("JSON encoding failed: {error}"))
}

#[cfg(test)]
mod tests;
