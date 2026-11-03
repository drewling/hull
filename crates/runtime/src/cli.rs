//! Headless command surface over the public Runtime facade.

use crate::{ManualAnswerLearningStatus, ProviderRequestDefaults, SeatTurnLimit};
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash,
    DecisionAnswer, DecisionId, DecisionOptionId, DecisionResponseKind, DecisionResponsePayload,
    DecisionValue, DeliveryPolicy, HeldDeliveryId, HeldDeliveryReason, HeldDeliverySource, Message,
    MessageId, MissionId, Occurrence, OccurrenceDisposition, OccurrenceId, OccurrenceKey,
    OccurrenceTiming, PresenceMode, ProjectId, ProjectRelativePath, QueueItemId, Role,
    RoutineDefinition, RoutineId, RunId, Scope, SeatId, SliceId, SourceRevision, TaskId, Timestamp,
    ViewAvailability, WakeId,
};
use hull_providers::ProviderEffort;
use hull_store::{
    AnswerDecisionInput, CreateMissionInput, CreateRoutineInput, CreateSliceInput,
    HeldDeliveryInput, RunRoutineNowInput, SetRoutinePausedInput,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    fmt, fs,
    path::{Path, PathBuf},
};

use crate::{DecisionInboxFilter, DecisionReadContext, Runtime, RuntimeCommand, ShutdownMode};
use tokio_util::sync::CancellationToken;

const ROSTER_LIMIT: usize = 500;
const PROJECT_LIST_LIMIT: usize = 500;
const TRANSCRIPT_PAGE_LIMIT: usize = 100;
const TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;
const STARTUP_LIMIT: usize = 10_000;

#[derive(Debug)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for CliError {}

impl From<crate::RuntimeError> for CliError {
    fn from(error: crate::RuntimeError) -> Self {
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

#[derive(Clone, Debug, PartialEq)]
pub enum CliCommand {
    Pipe {
        prompt: Option<String>,
        output_format: PipeOutputFormat,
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
    SeatUsage {
        seat: String,
        limit: usize,
        after: Option<hull_store::SeatUsageCursor>,
    },
    SeatContext {
        seat: String,
        system_prompt: Option<String>,
        append_system_prompt: Option<String>,
    },
    SeatSend {
        seat: String,
        text: String,
        route: Option<String>,
        source: Option<PathBuf>,
        effort: Option<ProviderEffort>,
        max_output_tokens: Option<u32>,
    },
    SeatStop {
        seat: String,
    },
    SeatUndo {
        seat: String,
    },
    SeatTurnLimit {
        seat: String,
        limit: Option<SeatTurnLimit>,
    },
    Projects,
    MissionCreate {
        name: String,
    },
    MissionList,
    MissionSlice {
        mission: String,
        name: String,
    },
    WorkCreate {
        seat: Option<String>,
        project: Option<String>,
        prompt: String,
    },
    WorkList {
        project: Option<String>,
    },
    WorkStatus {
        task: String,
        project: Option<String>,
    },
    TaskInput {
        task: String,
        project: Option<String>,
    },
    SeatRetry {
        seat: String,
        task: String,
    },
    RoutineCreate {
        definition: PathBuf,
    },
    RoutineList,
    RoutinePause {
        routine: String,
    },
    RoutineRunNow {
        routine: String,
    },
    Inbox,
    InboxAnswer {
        decision: String,
        option: String,
        response: Option<String>,
    },
    PresenceSet {
        mode: PresenceMode,
    },
    Briefing {
        cursor: Option<String>,
    },
    VoiceInstall,
}

mod args;
pub use args::{parse_args, usage};
mod compact;
mod help;
pub use help::{is_help_request, open_help_runtime};
mod init;
pub use init::is_init_request;
/// Recognizes the reserved seat-scoped `/undo` operation, including malformed argument forms.
#[must_use]
pub fn is_undo_request(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/undo")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}
mod headless_keychain;
mod mission_history;
mod pipe;
#[cfg(test)]
#[path = "cli/pipe_foreground_tests.rs"]
mod pipe_foreground_tests;
mod presence;
mod seat_send;
mod seat_usage;
pub use headless_keychain::{
    HeadlessKeychainGuard, suppress_keychain_prompts, suppress_keychain_prompts_for_command,
};
#[cfg(test)]
use pipe::usage_delta;
pub use pipe::{
    PipeRunLock, render_output, render_stream_event, resolve_pipe_input, run_foreground,
    run_pipe_prompt,
};
#[cfg(test)]
pub(crate) async fn process_foreground_tick_for_test(
    runtime: &Runtime,
    project: ProjectId,
    host_routes: &crate::HostProviderRoutes,
    holder: &str,
    source_revision: &SourceRevision,
    wake_retry_after: &mut std::collections::HashMap<WakeId, tokio::time::Instant>,
) -> Result<(), CliError> {
    pipe::process_foreground_tick(
        runtime,
        project,
        host_routes,
        holder,
        source_revision,
        crate::lifecycle::IdlePolicy {
            enabled: false,
            idle_after: chrono::Duration::zero(),
        },
        wake_retry_after,
    )
    .await
}
#[cfg(test)]
use seat_send::message_for_send;
use seat_send::send;
mod transcript;
mod work;

/// Resolves the same per-user data directory used by the app host.
///
/// # Errors
/// Returns an error when the home directory cannot be resolved.
pub fn default_data_dir() -> Result<PathBuf, CliError> {
    #[cfg(target_os = "macos")]
    {
        let home = env::var_os("HOME").ok_or_else(|| CliError("HOME is not set".into()))?;
        Ok(PathBuf::from(home).join("Library/Application Support/Hull"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(data) = env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(data).join("hull"));
        }
        let home = env::var_os("HOME").ok_or_else(|| CliError("HOME is not set".into()))?;
        Ok(PathBuf::from(home).join(".local/share/hull"))
    }
}

/// Opens the app-compatible Store and Runtime for one CLI process.
///
/// # Errors
/// Returns an error when the data directory, Store, or Runtime cannot be opened.
pub async fn open_runtime(data_dir: &Path) -> Result<(Runtime, ProjectId), CliError> {
    Box::pin(open_runtime_inner(data_dir, None)).await
}

/// Opens the app-compatible Runtime for a work-create command and explains coordinator contention.
///
/// # Errors
/// Returns an error when the data directory, Store, or Runtime cannot be opened. If the app
/// already owns the Store, reports that work was not started and should be started from the app.
pub async fn open_runtime_for_work_create(
    data_dir: &Path,
) -> Result<(Runtime, ProjectId), CliError> {
    Box::pin(open_runtime_inner(
        data_dir,
        Some("work not started: the app holds this project; start it from the app"),
    ))
    .await
}

async fn open_runtime_inner(
    data_dir: &Path,
    coordinator_busy_message: Option<&str>,
) -> Result<(Runtime, ProjectId), CliError> {
    let runtime_data_dir = data_dir.to_path_buf();
    let setup_data_dir = runtime_data_dir.clone();
    // Dropping this future does not stop an already-started blocking task. Workspace setup may
    // therefore finish in the background; Store acquisition remains the subsequent coordinator-gated step.
    let (project, launch_root) = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&setup_data_dir)
            .map_err(|error| CliError(format!("create data directory: {error}")))?;
        let project = load_or_create_project_id(&setup_data_dir)?;
        let launch_root = env::current_dir()
            .map_err(|error| CliError(format!("read current directory: {error}")))?;
        Ok::<_, CliError>((project, launch_root))
    })
    .await
    .map_err(|_| CliError("initialize CLI workspace: blocking worker failed".into()))??;
    let opened = match crate::open_host_runtime(&runtime_data_dir, project, &launch_root).await {
        Ok(opened) => opened,
        Err(crate::OpenHostRuntimeError::Store(
            hull_store::StoreError::CoordinatorAlreadyRunning,
        )) if let Some(message) = coordinator_busy_message => {
            return Err(CliError(message.to_owned()));
        }
        Err(error) => return Err(CliError(format!("open Hull Runtime: {error}"))),
    };
    let runtime = opened.runtime;
    match runtime.project_roster(project, 1).await {
        Ok(_) => {}
        Err(crate::RuntimeError::Store(hull_store::StoreError::ProjectNotFound)) => {
            runtime
                .submit(RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: "My workspace".to_owned(),
                    root: Some(launch_root),
                })
                .await?;
        }
        Err(error) => return Err(error.into()),
    }
    if let Err(_error) = runtime.ensure_default_project_lead(project).await {
        eprintln!("Lead team management is unavailable. Ordinary project work can continue.");
    }
    Ok((runtime, project))
}

fn load_or_create_project_id(data_dir: &Path) -> Result<ProjectId, CliError> {
    let path = data_dir.join("project-id");
    match fs::read_to_string(&path) {
        Ok(value) => parse_project_id(&value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let project = ProjectId::new();
            let temporary_path = data_dir.join(format!(".project-id-{}.tmp", project.as_uuid()));
            let create_result = fs::write(&temporary_path, project.as_uuid().to_string())
                .and_then(|()| fs::hard_link(&temporary_path, &path));
            let _ = fs::remove_file(&temporary_path);
            match create_result {
                Ok(()) => Ok(project),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let value = fs::read_to_string(&path)
                        .map_err(|error| CliError(format!("read workspace identity: {error}")))?;
                    parse_project_id(&value)
                }
                Err(error) => Err(CliError(format!("write workspace identity: {error}"))),
            }
        }
        Err(error) => Err(CliError(format!("read workspace identity: {error}"))),
    }
}

fn parse_project_id(value: &str) -> Result<ProjectId, CliError> {
    uuid::Uuid::parse_str(value.trim())
        .map(ProjectId::from_uuid)
        .map_err(|_| CliError("saved workspace identity is invalid".into()))
}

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
        CliCommand::VoiceInstall => Err(CliError(
            "voice install must run through the standalone CLI entrypoint".into(),
        )),
        CliCommand::Pipe { .. } => Err(CliError(
            "pipe mode requires the foreground command runner".into(),
        )),
        CliCommand::Run { .. } => Err(CliError(
            "run requires the foreground command runner".into(),
        )),
        CliCommand::Status => status(runtime, project).await,
        command @ (CliCommand::Seats
        | CliCommand::SeatTranscript { .. }
        | CliCommand::SeatUsage { .. }
        | CliCommand::SeatContext { .. }) => {
            execute_seat_read(runtime, project, command, cancellation).await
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
                true,
            ))
            .await
        }
        CliCommand::SeatStop { seat } => stop(runtime, project, seat).await,
        CliCommand::SeatUndo { seat } => undo(runtime, project, artifact_root, seat).await,
        CliCommand::SeatTurnLimit { seat, limit } => {
            set_seat_turn_limit(runtime, project, seat, *limit).await
        }
        CliCommand::Projects => projects(runtime).await,
        CliCommand::MissionCreate { name } => mission_create(runtime, project, name).await,
        CliCommand::MissionList => {
            mission_history::mission_list(runtime, project, cancellation).await
        }
        CliCommand::MissionSlice { mission, name } => {
            mission_slice(runtime, project, mission, name).await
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
        CliCommand::WorkStatus {
            task,
            project: selected,
        } => work::work_status(runtime, project, selected.as_deref(), task).await,
        command @ (CliCommand::TaskInput { .. } | CliCommand::SeatRetry { .. }) => {
            execute_task_recovery(runtime, project, command).await
        }
        command @ (CliCommand::RoutineCreate { .. }
        | CliCommand::RoutineList
        | CliCommand::RoutinePause { .. }
        | CliCommand::RoutineRunNow { .. }) => execute_routine(runtime, project, command).await,
        CliCommand::Inbox => inbox(runtime, project).await,
        command @ (CliCommand::PresenceSet { .. } | CliCommand::Briefing { .. }) => {
            execute_presence(runtime, project, command).await
        }
        command @ CliCommand::InboxAnswer { .. } => {
            execute_inbox_answer(runtime, project, command).await
        }
    }
}

async fn execute_inbox_answer(
    runtime: &Runtime,
    project: ProjectId,
    command: &CliCommand,
) -> Result<Value, CliError> {
    match command {
        CliCommand::InboxAnswer {
            decision,
            option,
            response,
        } => {
            Box::pin(answer_inbox(
                runtime,
                project,
                decision,
                option,
                response.as_deref(),
            ))
            .await
        }
        _ => Err(CliError("unsupported inbox answer command dispatch".into())),
    }
}

async fn execute_presence(
    runtime: &Runtime,
    project: ProjectId,
    command: &CliCommand,
) -> Result<Value, CliError> {
    match command {
        CliCommand::PresenceSet { mode } => presence::set(runtime, *mode).await,
        CliCommand::Briefing { cursor } => {
            presence::briefing(runtime, project, cursor.as_deref()).await
        }
        _ => Err(CliError("unsupported presence command dispatch".into())),
    }
}

async fn execute_seat_read(
    runtime: &Runtime,
    project: ProjectId,
    command: &CliCommand,
    cancellation: CancellationToken,
) -> Result<Value, CliError> {
    match command {
        CliCommand::Seats => {
            let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
            serde_json::to_value(snapshot).map_err(json_error)
        }
        CliCommand::SeatTranscript { seat, cursor } => {
            transcript::transcript(runtime, project, seat, *cursor, cancellation).await
        }
        CliCommand::SeatUsage { seat, limit, after } => {
            seat_usage::inspect(runtime, project, seat, *limit, after.clone()).await
        }
        CliCommand::SeatContext {
            seat,
            system_prompt,
            append_system_prompt,
        } => {
            let seat = parse_id::<SeatId>(seat, "seat")?;
            let snapshot = runtime
                .prompt_context(
                    project,
                    seat,
                    crate::PromptContextOptions {
                        system_prompt: system_prompt.clone(),
                        append_system_prompt: append_system_prompt.clone(),
                    },
                )
                .await?;
            serde_json::to_value(snapshot).map_err(json_error)
        }
        _ => Err(CliError("invalid seat inspection command".into())),
    }
}

async fn execute_task_recovery(
    runtime: &Runtime,
    project: ProjectId,
    command: &CliCommand,
) -> Result<Value, CliError> {
    match command {
        CliCommand::TaskInput {
            task,
            project: selected,
        } => work::task_input(runtime, project, selected.as_deref(), task).await,
        CliCommand::SeatRetry { seat, task } => {
            Box::pin(seat_send::retry(runtime, project, seat, task)).await
        }
        _ => Err(CliError("invalid task recovery command".into())),
    }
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
            .filter(|task| !task.queue_items.is_empty())
            .count(),
        "seats": seats.seats.len(),
        "awake_seats": seats.seats.iter().filter(|seat| matches!(seat.lifecycle, ViewAvailability::Available(hull_core::SeatLifecycleState::Awake))).count(),
        "due_wakes": wakes.len(),
    }))
}

async fn mission_create(
    runtime: &Runtime,
    project: ProjectId,
    name: &str,
) -> Result<Value, CliError> {
    let mission = MissionId::new();
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: name.to_owned(),
                goal: None,
                done_condition: None,
            },
        })
        .await?;
    Ok(json!({"project": project, "mission": mission, "name": name}))
}

async fn mission_slice(
    runtime: &Runtime,
    project: ProjectId,
    mission: &str,
    name: &str,
) -> Result<Value, CliError> {
    let mission = parse_id::<MissionId>(mission, "mission")?;
    let slice = SliceId::new();
    runtime
        .submit(RuntimeCommand::CreateSlice {
            input: CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(mission), None)
                    .map_err(|error| CliError(error.to_string()))?,
                slice,
                name: name.to_owned(),
            },
        })
        .await?;
    Ok(json!({"project": project, "mission": mission, "slice": slice, "name": name}))
}

async fn projects(runtime: &Runtime) -> Result<Value, CliError> {
    let page = runtime.list_projects(0, PROJECT_LIST_LIMIT).await?;
    serde_json::to_value(page).map_err(json_error)
}

async fn undo(
    runtime: &Runtime,
    project: ProjectId,
    fallback_root: &Path,
    seat: &str,
) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    let result = runtime
        .undo_latest_project_turn(project, seat, fallback_root.to_path_buf())
        .await?;
    serde_json::to_value(result).map_err(json_error)
}

async fn set_seat_turn_limit(
    runtime: &Runtime,
    project: ProjectId,
    seat: &str,
    limit: Option<SeatTurnLimit>,
) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    runtime
        .store_call(move |store| store.project_seat(project, seat))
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

async fn stop(runtime: &Runtime, project: ProjectId, seat_id: &str) -> Result<Value, CliError> {
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    let current_run = runtime
        .store_call(move |store| store.project_seat_current_run(project, seat_id))
        .await
        .map_err(project_seat_cli_error)?;
    let Some(run) = (match current_run {
        ViewAvailability::Available(run) => run,
        _ => None,
    }) else {
        return Ok(json!({ "seat": seat_id, "stopped": false, "reason": "no active run" }));
    };
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await?;
    Ok(json!({ "seat": seat_id, "run": run, "stopped": true }))
}

fn project_seat_cli_error(error: crate::RuntimeError) -> CliError {
    match error {
        crate::RuntimeError::Store(hull_store::StoreError::SeatNotFound) => {
            CliError("seat was not found in this project".into())
        }
        error => error.into(),
    }
}

async fn execute_routine(
    runtime: &Runtime,
    project: ProjectId,
    command: &CliCommand,
) -> Result<Value, CliError> {
    match command {
        CliCommand::RoutineCreate { definition } => {
            let definition_display = definition.display().to_string();
            let definition_path = definition.clone();
            let bytes = runtime
                .blocking_call(move || Ok(fs::read(definition_path)))
                .await?
                .map_err(|error| {
                    CliError(format!(
                        "read routine definition {definition_display}: {error}"
                    ))
                })?;
            let definition: RoutineDefinition = serde_json::from_slice(&bytes)
                .map_err(|error| CliError(format!("parse routine definition: {error}")))?;
            if definition.scope.project() != project {
                return Err(CliError(
                    "routine definition belongs to a different project".into(),
                ));
            }
            let routine = definition.id;
            let scheduled_at = Timestamp::now();
            runtime
                .create_routine(CreateRoutineInput {
                    command_id: CommandId::new(),
                    scheduled_at,
                    definition,
                })
                .await?;
            Ok(json!({"project": project, "routine": routine, "created": true}))
        }
        CliCommand::RoutineList => {
            let page = runtime.list_routines(project, 0, 200).await?;
            serde_json::to_value(page).map_err(json_error)
        }
        CliCommand::RoutinePause { routine } => {
            let routine = parse_id::<RoutineId>(routine, "routine")?;
            let item = runtime
                .routine(project, routine)
                .await?
                .ok_or_else(|| CliError("routine was not found in this project".into()))?;
            if item.deleted_at.is_some() {
                return Err(CliError("routine was deleted".into()));
            }
            runtime
                .set_routine_paused(SetRoutinePausedInput {
                    command_id: CommandId::new(),
                    routine,
                    expected_revision: item.definition.revision,
                    paused_at: Timestamp::now(),
                    paused: true,
                })
                .await?;
            Ok(json!({"project": project, "routine": routine, "paused": true}))
        }
        CliCommand::RoutineRunNow { routine } => {
            let routine = parse_id::<RoutineId>(routine, "routine")?;
            let item = runtime
                .routine(project, routine)
                .await?
                .ok_or_else(|| CliError("routine was not found in this project".into()))?;
            if item.deleted_at.is_some() {
                return Err(CliError("routine was deleted".into()));
            }
            let command_id = CommandId::new();
            let requested_at = Timestamp::now();
            let occurrence = Occurrence {
                id: OccurrenceId::new(),
                key: OccurrenceKey::RunNow {
                    command: command_id,
                },
                routine,
                routine_revision: item.definition.revision,
                timing: OccurrenceTiming::RunNow { requested_at },
                disposition: OccurrenceDisposition::Pending,
                task: Some(TaskId::new()),
                obligation: Some(QueueItemId::new()),
                wake: Some(WakeId::new()),
                run: None,
                created_at: requested_at,
                delivered_at: None,
                started_at: None,
                finished_at: None,
                result: None,
            };
            let outcome = runtime
                .run_routine_now(RunRoutineNowInput {
                    command_id,
                    routine,
                    expected_revision: item.definition.revision,
                    requested_at,
                    occurrence,
                    title: item.definition.work.outcome,
                })
                .await?;
            serde_json::to_value(outcome).map_err(json_error)
        }
        _ => unreachable!("execute_routine only receives routine commands"),
    }
}

async fn inbox(runtime: &Runtime, project: ProjectId) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
        .await?;
    serde_json::to_value(page).map_err(json_error)
}

async fn answer_inbox(
    runtime: &Runtime,
    project: ProjectId,
    decision_id: &str,
    option_id: &str,
    response: Option<&str>,
) -> Result<Value, CliError> {
    let decision_id = parse_id::<DecisionId>(decision_id, "decision")?;
    let option_id = parse_id::<DecisionOptionId>(option_id, "option")?;
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 100)
        .await?;
    let decision = page
        .decisions
        .iter()
        .find(|item| item.request.id == decision_id)
        .ok_or_else(|| CliError("decision is not waiting in this project's inbox".into()))?;
    let option = decision
        .request
        .response_options
        .iter()
        .find(|item| item.id == option_id)
        .ok_or_else(|| CliError("option does not belong to this decision".into()))?;
    let payload = match option.response {
        DecisionResponseKind::Choose => DecisionResponsePayload::Choose {
            value: DecisionValue::Text(
                response
                    .ok_or_else(|| CliError("this option needs a response value".into()))?
                    .to_owned(),
            ),
        },
        DecisionResponseKind::Approve => DecisionResponsePayload::Approve,
        DecisionResponseKind::Reject => DecisionResponsePayload::Reject {
            reason: response.map(str::to_owned),
        },
        DecisionResponseKind::Defer => DecisionResponsePayload::Defer { until: None },
        DecisionResponseKind::ResolveBlock => DecisionResponsePayload::ResolveBlock {
            answer: response
                .ok_or_else(|| CliError("this option needs an answer".into()))?
                .to_owned(),
        },
    };
    let command = CommandId::new();
    let answer = DecisionAnswer {
        decision: decision_id,
        expected_revision: decision.request.revision,
        command,
        actor: Actor::User,
        origin: AnswerOrigin::Manual,
        selected_option: option_id,
        payload,
        proposal: decision.request.proposal.clone(),
        model_proposal: None,
        note: None,
    };
    let continuation_wake = (decision.blocker_pin.is_some()
        || matches!(
            &answer.payload,
            DecisionResponsePayload::ResolveBlock { .. }
        ))
    .then(WakeId::new);
    let submission = runtime
        .answer_decision_with_learning(AnswerDecisionInput {
            answer,
            fence: None,
            continuation_wake,
        })
        .await?;
    let learning = match submission.learning {
        ManualAnswerLearningStatus::NotApplicable => "not_applicable",
        ManualAnswerLearningStatus::Disabled => "disabled",
        ManualAnswerLearningStatus::Drained => "drained",
        ManualAnswerLearningStatus::Unavailable => "unavailable",
    };
    Ok(json!({ "decision": decision_id, "answered": true, "learning": learning }))
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str, label: &str) -> Result<T, CliError> {
    serde_json::from_value(Value::String(value.to_owned()))
        .map_err(|_| CliError(format!("invalid {label} ID")))
}

#[allow(clippy::needless_pass_by_value)]
fn json_error(error: serde_json::Error) -> CliError {
    CliError(format!("JSON encoding failed: {error}"))
}

fn provider_usage_events(snapshots: Vec<crate::ProviderUsageSnapshot>) -> Vec<Value> {
    snapshots
        .into_iter()
        .map(|snapshot| {
            json!({
                "provider_id": snapshot.provider_id.as_str(),
                "provider_name": snapshot.provider_name,
                "route_id": snapshot.route_id.as_str(),
                "plan_name": snapshot.plan_name,
                "windows": snapshot.windows.into_iter().map(|window| json!({
                    "label": window.label,
                    "used_fraction": window.used_fraction,
                    "resets_at_unix_seconds": window.resets_at_unix_seconds,
                })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompactContextInput, RuntimeCommand, ShutdownMode};
    use hull_core::{DomainEvent, EventCursor};

    #[tokio::test]
    async fn cli_compact_requires_a_target_seat_and_does_not_create_a_task() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let artifact_root = directory.path().join("artifacts");

        let error = send(
            &runtime,
            project,
            &artifact_root,
            "not-a-seat-id",
            "/compact Preserve the unresolved migration decision",
            None,
            None,
            None,
            None,
            false,
        )
        .await
        .expect_err("compact must not fall through to task creation");

        assert!(error.to_string().to_lowercase().contains("seat"));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(
            !events
                .events
                .iter()
                .any(|event| matches!(event.event, DomainEvent::TaskCreated { .. }))
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn failed_compact_releases_its_acquired_owner_for_the_next_send() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = crate::tests::test_runtime(directory.path());
        let project = ProjectId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "failed-compact-owner-release".into(),
                root: Some(directory.path().to_path_buf()),
            })
            .await
            .unwrap();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap();

        let command = CommandId::new();
        let (owner, holder) =
            seat_send::acquire_compact_owner(&runtime, project, seat, command, Timestamp::now())
                .await
                .unwrap();
        let _error = compact::start(
            &runtime,
            CompactContextInput {
                command_id: command,
                project,
                seat,
                owner,
                route: hull_providers::RouteId::from("scripted-route"),
                what_to_keep: None,
                effort: None,
                max_output_tokens: None,
                cancellation: CancellationToken::new(),
            },
            Some(holder),
        )
        .await
        .expect_err("an empty completed history should fail compact without provider dispatch");

        let (next_owner, next_holder) = seat_send::acquire_compact_owner(
            &runtime,
            project,
            seat,
            CommandId::new(),
            Timestamp::now(),
        )
        .await
        .expect("a failed compact must not block the seat's next send");
        runtime
            .release_owner(project, next_owner, next_holder)
            .await
            .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn compact_cli_recovers_reopened_project_before_acquiring_owner() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();

        let (runtime, reopened_project) = open_runtime(directory.path()).await.unwrap();
        assert_eq!(reopened_project, project);
        let (owner, holder) = seat_send::acquire_compact_owner(
            &runtime,
            project,
            seat,
            CommandId::new(),
            Timestamp::now(),
        )
        .await
        .expect("compact startup recovery should open the project before owner admission");
        runtime.release_owner(project, owner, holder).await.unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cli_workspace_uses_the_launch_directory_as_its_project_root() {
        let data_dir = tempfile::tempdir().unwrap();
        let launch_directory = env::current_dir().unwrap();
        let (runtime, project) = open_runtime(data_dir.path()).await.unwrap();
        let roster = runtime.project_roster(project, 1).await.unwrap();
        assert_eq!(
            roster.project.root.as_deref(),
            Some(launch_directory.as_path())
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cli_startup_rejects_invalid_saved_workspace_identity_before_opening_store() {
        let data_dir = tempfile::tempdir().unwrap();
        fs::write(data_dir.path().join("project-id"), "not-a-uuid").unwrap();

        assert!(matches!(
            open_runtime(data_dir.path()).await,
            Err(error) if error.to_string() == "saved workspace identity is invalid"
        ));
        assert!(!data_dir.path().join("hull.sqlite").exists());
    }

    #[tokio::test]
    async fn overlapping_cli_startup_setup_keeps_one_workspace_identity() {
        let data_dir = tempfile::tempdir().unwrap();
        let first_dir = data_dir.path().to_path_buf();
        let second_dir = first_dir.clone();

        let (first, second) = tokio::join!(
            tokio::task::spawn_blocking(move || load_or_create_project_id(&first_dir)),
            tokio::task::spawn_blocking(move || load_or_create_project_id(&second_dir)),
        );

        assert_eq!(first.unwrap().unwrap(), second.unwrap().unwrap());
    }

    #[tokio::test]
    async fn cli_seat_turn_limit_updates_and_clears_durable_setting() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap();
        let run = |value: &'static str| {
            let runtime = runtime.clone();
            let seat = seat.to_string();
            let artifact_root = directory.path().join("artifacts");
            async move {
                execute(
                    &runtime,
                    project,
                    &artifact_root,
                    &CliCommand::SeatTurnLimit {
                        seat,
                        limit: match value {
                            "default" => None,
                            "unlimited" => Some(SeatTurnLimit::Unlimited),
                            _ => Some(SeatTurnLimit::Limited(value.parse().unwrap())),
                        },
                    },
                )
                .await
                .unwrap()
            }
        };

        assert_eq!(run("7").await["turn_limit"]["rounds"], 7);
        assert_eq!(run("unlimited").await["turn_limit"]["mode"], "unlimited");
        let default_setting = run("default").await["turn_limit"].clone();
        assert_eq!(default_setting, json!({ "mode": "default" }));
        assert_eq!(runtime.seat_turn_limit(seat).await.unwrap(), None);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cli_slash_send_uses_runtime_discovery_and_keeps_the_original_message() {
        let data_dir = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        fs::create_dir_all(workspace.path().join(".agents/commands")).unwrap();
        fs::write(
            workspace.path().join(".agents/commands/review.md"),
            "Review the project request: $ARGUMENTS",
        )
        .unwrap();
        let (runtime, _) = open_runtime(data_dir.path()).await.unwrap();
        let project = ProjectId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Command fixture".to_owned(),
                root: Some(workspace.path().to_path_buf()),
            })
            .await
            .unwrap();

        let message = message_for_send(&runtime, project, "/review inspect logging")
            .await
            .unwrap();
        assert_eq!(message.content().len(), 2);
        assert!(matches!(
            &message.content()[0],
            ContentBlock::Text { text } if text.contains("Review the project request: inspect logging")
        ));
        assert!(matches!(
            &message.content()[1],
            ContentBlock::Text { text } if text == "/review inspect logging"
        ));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn cli_held_send_persists_the_message_artifact_before_returning() {
        let data_dir = tempfile::tempdir().unwrap();
        let (runtime, project) = open_runtime(data_dir.path()).await.unwrap();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "implementer".into(),
            })
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.set_seat_delivery_policy(
                    CommandId::new(),
                    project,
                    seat,
                    None,
                    0,
                    DeliveryPolicy::Paused,
                )
            })
            .await
            .unwrap();

        let artifact_root = data_dir.path().join("artifacts");
        let result = send(
            &runtime,
            project,
            &artifact_root,
            &seat.to_string(),
            "Keep this request until delivery resumes",
            None,
            None,
            None,
            None,
            true,
        )
        .await
        .unwrap();

        assert_eq!(result["held"], true);
        let delivery = result["delivery"].as_str().unwrap();
        let path = artifact_root
            .join("cli/held")
            .join(format!("{delivery}.json"));
        let bytes = fs::read(path).unwrap();
        let message: Message = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(
            message.content().first(),
            Some(ContentBlock::Text { text }) if text == "Keep this request until delivery resumes"
        ));

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn open_runtime_loads_host_provider_routes_without_credentials() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            crate::host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();

        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let status = execute(
            &runtime,
            project,
            &directory.path().join("artifacts"),
            &CliCommand::Status,
        )
        .await
        .unwrap();
        assert_eq!(status["project"], project.to_string());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn pipe_start_ensures_native_seat_for_one_shot_delivery() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            crate::host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();

        let seat = runtime
            .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
                request_id: CommandId::new(),
                project,
                candidate_seat: SeatId::new(),
                explicitly_selected_seat: None,
            })
            .await
            .unwrap()
            .seat;
        let snapshot = runtime
            .seat_view_snapshot(project, ROSTER_LIMIT)
            .await
            .unwrap();
        let view = snapshot
            .seats
            .iter()
            .find(|item| item.seat == seat)
            .unwrap();
        assert_eq!(
            view.delivery.desired_policy,
            ViewAvailability::Available(DeliveryPolicy::Automatic)
        );

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn pipe_input_combines_piped_context_and_prompt_without_accepting_empty_input() {
        assert_eq!(
            resolve_pipe_input(Some("review this"), " diff ").unwrap(),
            "Context from stdin:\ndiff\n\nreview this"
        );
        assert_eq!(resolve_pipe_input(None, " hi ").unwrap(), "hi");
        assert!(resolve_pipe_input(Some("  "), "\n").is_err());
    }

    #[test]
    fn pipe_usage_delta_reads_tagged_available_seat_usage() {
        let before = json!({
            "availability": "available",
            "value": {
                "status": "known",
                "token_coverage": "complete",
                "tokens": {"input": 2, "output": 3, "cache_read": 0, "cache_write": 0},
                "cost_coverage": "complete",
                "costs": [{"currency": "USD", "micros": 10}]
            }
        });
        let after = json!({
            "availability": "available",
            "value": {
                "status": "known",
                "token_coverage": "complete",
                "tokens": {"input": 5, "output": 8, "cache_read": 1, "cache_write": 0},
                "cost_coverage": "complete",
                "costs": [{"currency": "USD", "micros": 25}]
            }
        });
        let delta = usage_delta(&before, &after);
        assert_eq!(delta["tokens"]["input"], 3);
        assert_eq!(delta["tokens"]["output"], 5);
        assert_eq!(delta["costs"][0]["micros"], 15);
    }

    #[test]
    fn pipe_usage_delta_omits_counters_when_the_previous_value_is_unknown() {
        let before = json!({
            "availability": "available",
            "value": {
                "tokens": {"input": 4, "output": 2, "cache_read": null}
            }
        });
        let after = json!({
            "availability": "available",
            "value": {
                "tokens": {"input": 7, "output": 3, "cache_read": 5}
            }
        });

        let delta = usage_delta(&before, &after);

        assert_eq!(delta["tokens"]["input"], 3);
        assert_eq!(delta["tokens"]["output"], 1);
        assert!(delta["tokens"].get("cache_read").is_none());
    }

    #[tokio::test]
    async fn routine_commands_create_list_run_now_and_pause() {
        use hull_core::{MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineRevision};

        let directory = tempfile::tempdir().unwrap();
        fs::write(
            crate::host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Routine target".into(),
                role: "assistant".into(),
            })
            .await
            .unwrap();

        let artifact_root = directory.path().join("artifacts");
        let payload_path =
            ProjectRelativePath::new(format!("{project}/routine-work.json")).unwrap();
        let payload = br#"{"version":1,"messages":[{"role":"user","content":"hi"}]}"#;
        let payload_file = artifact_root.join(payload_path.as_str());
        fs::create_dir_all(payload_file.parent().unwrap()).unwrap();
        fs::write(&payload_file, payload).unwrap();
        let definition_path = directory.path().join("routine-definition.json");
        let definition = RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(project, None, None).unwrap(),
            target: seat,
            work: PinnedRoutineWork {
                outcome: "Check the project".into(),
                done_condition: "Project is checked".into(),
                payload: ArtifactRef {
                    path: payload_path.clone(),
                    content_hash: ContentHash::sha256(payload),
                    media_type: Some("application/json".into()),
                },
                source_revision: SourceRevision::new(
                    payload_path.clone(),
                    ContentHash::sha256(payload),
                ),
            },
            recurrence: Recurrence::OneOff {
                at: Timestamp::now(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        fs::write(&definition_path, serde_json::to_vec(&definition).unwrap()).unwrap();

        let created = execute(
            &runtime,
            project,
            &artifact_root,
            &CliCommand::RoutineCreate {
                definition: definition_path,
            },
        )
        .await
        .unwrap();
        assert_eq!(created["routine"], definition.id.to_string());
        let routine_id = definition.id.to_string();
        let listed = execute(&runtime, project, &artifact_root, &CliCommand::RoutineList)
            .await
            .unwrap();
        assert_eq!(listed["routines"][0]["definition"]["id"], routine_id);

        let ran = execute(
            &runtime,
            project,
            &artifact_root,
            &CliCommand::RoutineRunNow {
                routine: routine_id.clone(),
            },
        )
        .await
        .unwrap();
        assert_eq!(ran["newly_created"], true);
        assert_eq!(ran["occurrence"]["routine"], routine_id);

        let paused = execute(
            &runtime,
            project,
            &artifact_root,
            &CliCommand::RoutinePause {
                routine: definition.id.to_string(),
            },
        )
        .await
        .unwrap();
        assert_eq!(paused["paused"], true);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn routine_create_preserves_definition_read_error_context() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let artifact_root = directory.path().join("artifacts");
        let missing_definition = directory.path().join("missing-routine.json");

        let error = execute(
            &runtime,
            project,
            &artifact_root,
            &CliCommand::RoutineCreate {
                definition: missing_definition.clone(),
            },
        )
        .await
        .unwrap_err();
        assert!(error.0.starts_with(&format!(
            "read routine definition {}:",
            missing_definition.display()
        )));

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
