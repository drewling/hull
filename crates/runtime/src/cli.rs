//! Headless command surface over the public Runtime facade.

use crate::SeatTurnLimit;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash,
    DecisionAnswer, DecisionId, DecisionOptionId, DecisionResponseKind, DecisionResponsePayload,
    DecisionValue, DeliveryPolicy, DomainEvent, EventCursor, HeldDeliveryId, HeldDeliveryReason,
    HeldDeliverySource, Message, MessageId, MissionId, Occurrence, OccurrenceDisposition,
    OccurrenceId, OccurrenceKey, OccurrenceTiming, ProjectId, ProjectRelativePath, QueueItemId,
    Role, RoutineDefinition, RoutineId, RunId, RunState, Scope, SeatId, SeatViewSnapshot, SliceId,
    SourceRevision, TaskId, Timestamp, ViewAvailability, WakeId,
};
use hull_providers::ProviderEffort;
use hull_store::{
    AnswerDecisionInput, CreateMissionInput, CreateRoutineInput, CreateSliceInput, CreateWorkInput,
    HeldDeliveryInput, RunRoutineNowInput, SetRoutinePausedInput,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env,
    error::Error,
    fmt, fs,
    path::{Path, PathBuf},
};

use crate::{
    DecisionInboxFilter, DecisionReadContext, Runtime, RuntimeCommand, ShutdownMode,
    eligible_seat_ids,
};
use tokio_util::sync::CancellationToken;

const ROSTER_LIMIT: usize = 500;
const PROJECT_LIST_LIMIT: usize = 500;
const TRANSCRIPT_PAGE_LIMIT: usize = 100;
const TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;
const STARTUP_LIMIT: usize = 10_000;
const MISSION_HISTORY_EVENT_LIMIT: usize = 100_000;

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
}

mod args;
pub use args::{parse_args, usage};
mod pipe;
#[cfg(test)]
use pipe::usage_delta;
pub use pipe::{
    PipeRunLock, render_output, render_stream_event, resolve_pipe_input, run_foreground,
    run_pipe_prompt,
};
mod transcript;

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
    fs::create_dir_all(data_dir)
        .map_err(|error| CliError(format!("create data directory: {error}")))?;
    let project = load_or_create_project_id(data_dir)?;
    let launch_root =
        env::current_dir().map_err(|error| CliError(format!("read current directory: {error}")))?;
    let opened = match crate::open_host_runtime(data_dir, project, &launch_root).await {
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
    Ok((runtime, project))
}

fn load_or_create_project_id(data_dir: &Path) -> Result<ProjectId, CliError> {
    let path = data_dir.join("project-id");
    match fs::read_to_string(&path) {
        Ok(value) => uuid::Uuid::parse_str(value.trim())
            .map(ProjectId::from_uuid)
            .map_err(|_| CliError("saved workspace identity is invalid".into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let project = ProjectId::new();
            fs::write(&path, project.as_uuid().to_string())
                .map_err(|error| CliError(format!("write workspace identity: {error}")))?;
            Ok(project)
        }
        Err(error) => Err(CliError(format!("read workspace identity: {error}"))),
    }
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

/// Executes a CLI request while allowing transcript traversal to stop at a page boundary.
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
        CliCommand::Pipe { .. } => Err(CliError(
            "pipe mode requires the foreground command runner".into(),
        )),
        CliCommand::Run { .. } => Err(CliError(
            "run requires the foreground command runner".into(),
        )),
        CliCommand::Status => status(runtime, project).await,
        CliCommand::Seats => {
            let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
            serde_json::to_value(snapshot).map_err(json_error)
        }
        CliCommand::SeatTranscript { seat } => {
            transcript::transcript(runtime, project, seat, cancellation).await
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
        CliCommand::MissionList => mission_list(runtime, project).await,
        CliCommand::MissionSlice { mission, name } => {
            mission_slice(runtime, project, mission, name).await
        }
        CliCommand::WorkCreate {
            seat,
            project: selected,
            prompt,
        } => {
            Box::pin(work_create(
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
            work_list(runtime, project, selected.as_deref()).await
        }
        CliCommand::WorkStatus {
            task,
            project: selected,
        } => work_status(runtime, project, selected.as_deref(), task).await,
        command @ (CliCommand::RoutineCreate { .. }
        | CliCommand::RoutineList
        | CliCommand::RoutinePause { .. }
        | CliCommand::RoutineRunNow { .. }) => execute_routine(runtime, project, command).await,
        CliCommand::Inbox => inbox(runtime, project).await,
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
        "tasks": snapshot.tasks.len(),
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

async fn mission_list(runtime: &Runtime, project: ProjectId) -> Result<Value, CliError> {
    let mut cursor = EventCursor::ZERO;
    let mut missions = std::collections::BTreeMap::<String, Value>::new();
    let mut event_count = 0;
    loop {
        let page = runtime.events_after(project, cursor).await?;
        if page.events.is_empty() {
            break;
        }
        event_count += page.events.len();
        if event_count > MISSION_HISTORY_EVENT_LIMIT {
            return Err(CliError(
                "mission history exceeds the CLI listing limit".into(),
            ));
        }
        for envelope in page.events {
            match envelope.event {
                DomainEvent::MissionCreated { mission, name } => {
                    missions.insert(
                        mission.to_string(),
                        json!({"id": mission, "name": name, "slices": []}),
                    );
                }
                DomainEvent::SliceCreated {
                    mission,
                    slice,
                    name,
                } => {
                    let Some(mission_value) = missions.get_mut(&mission.to_string()) else {
                        return Err(CliError(
                            "mission history is missing a parent mission event".into(),
                        ));
                    };
                    mission_value["slices"]
                        .as_array_mut()
                        .expect("mission slices are initialized as an array")
                        .push(json!({"id": slice, "name": name}));
                }
                _ => {}
            }
        }
        if page.next_cursor == cursor {
            return Err(CliError("mission history cursor did not advance".into()));
        }
        cursor = page.next_cursor;
    }
    Ok(json!({"project": project, "missions": missions.into_values().collect::<Vec<_>>() }))
}

async fn selected_project(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
) -> Result<ProjectId, CliError> {
    let project = project
        .map(|id| parse_id::<ProjectId>(id, "project"))
        .transpose()?
        .unwrap_or(default_project);
    runtime.project_roster(project, 1).await?;
    Ok(project)
}

fn select_work_seat(
    snapshot: &SeatViewSnapshot,
    requested: Option<&str>,
) -> Result<SeatId, CliError> {
    if !matches!(snapshot.availability, ViewAvailability::Available(())) {
        return Err(CliError(
            "seat availability is unknown; try again later".into(),
        ));
    }
    let eligible = eligible_seat_ids(snapshot);
    if let Some(requested) = requested {
        let requested = parse_id::<SeatId>(requested, "seat")?;
        return eligible
            .into_iter()
            .find(|seat| *seat == requested)
            .ok_or_else(|| {
                CliError("that seat is unavailable; choose another seat or Auto".into())
            });
    }
    eligible
        .first()
        .copied()
        .ok_or_else(|| CliError("no available seat; choose a seat or try again later".into()))
}

async fn work_create(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    seat: Option<&str>,
    prompt: &str,
    artifact_root: &Path,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let roster = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let mut seat = select_work_seat(&roster, seat)?;
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(CliError("work prompt must not be empty".into()));
    }
    let data_dir = artifact_root
        .parent()
        .ok_or_else(|| CliError("artifact directory has no data directory".into()))?;
    let start_route = configured_work_route(data_dir)?;
    if start_route.is_some() {
        seat = runtime
            .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
                request_id: CommandId::new(),
                project,
                candidate_seat: seat,
                explicitly_selected_seat: Some(seat),
            })
            .await?
            .seat;
    }
    let title = task_title(prompt);
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: scope.clone(),
                title: title.clone(),
                outcome: prompt.to_owned(),
                done_condition: "The requested work is complete and verified.".into(),
                first_obligation: obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await?;
    let start_result = if let Some(route) = start_route {
        Some(
            Box::pin(start_created_work(
                runtime, project, task, seat, scope, prompt, route,
            ))
            .await?,
        )
    } else {
        None
    };
    Ok(json!({
        "project": project,
        "task": task,
        "queue_item": obligation,
        "seat": seat,
        "title": title,
        "status": "queued",
        "run": start_result.map(|(run, _)| run),
        "run_status": start_result.map_or("not_started", |(_, state)| state),
        "start_reason": start_result.is_none().then_some("no configured provider route; work remains queued")
    }))
}

async fn start_created_work(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    scope: hull_core::Scope,
    prompt: &str,
    route: CliWorkRoute,
) -> Result<(RunId, &'static str), CliError> {
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: prompt.to_owned(),
        }],
    );
    let input = runtime
        .write_work_execution_input_artifact(project, task, vec![message.clone()])
        .await?;
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input,
        })
        .await?;
    let run = RunId::new();
    let receipt = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope,
            owner: seat,
            route: route.route,
            route_source: route.source,
            messages: vec![message],
            max_output_tokens: route.max_output_tokens,
            effort: route.effort,
        })
        .await
        .map_err(|error| {
            CliError(format!(
                "work {task} was created and remains queued, but run {run} failed: {error}"
            ))
        })?;
    if receipt.task != Some(task) {
        return Err(CliError(format!(
            "work {task} was created, but Runtime did not confirm its provider run"
        )));
    }
    let snapshot = runtime.startup_snapshot(project, STARTUP_LIMIT).await?;
    let state = snapshot
        .runs
        .iter()
        .rev()
        .find(|record| record.context.run == run)
        .map_or("unknown", |record| run_state_name(record.state));
    Ok((run, state))
}

struct CliWorkRoute {
    route: hull_providers::RouteId,
    source: SourceRevision,
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
}

fn configured_work_route(data_dir: &Path) -> Result<Option<CliWorkRoute>, CliError> {
    let config = crate::load_host_provider_routes(data_dir)
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
    let Some(route) = config.default_route else {
        return Ok(None);
    };
    let Some(summary) = config
        .route_summaries
        .iter()
        .find(|summary| summary.id == route)
    else {
        return Ok(None);
    };
    if !summary.has_credential_metadata {
        return Ok(None);
    }
    let Some(source) = config.route_source else {
        return Ok(None);
    };
    let defaults = config
        .request_defaults
        .iter()
        .find(|(configured, _)| configured == &route)
        .map(|(_, defaults)| *defaults)
        .unwrap_or_default();
    Ok(Some(CliWorkRoute {
        route,
        source,
        effort: defaults.effort,
        max_output_tokens: defaults.max_output_tokens,
    }))
}

async fn work_list(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let snapshot = runtime.snapshot(project).await?;
    let run_snapshot = runtime.startup_snapshot(project, STARTUP_LIMIT).await?;
    let mut runs_by_task = HashMap::new();
    for record in run_snapshot.runs {
        runs_by_task.insert(record.context.task, (record.context.run, record.state));
    }
    let works = snapshot
        .tasks
        .into_iter()
        .map(|task| {
            let status = task_status(task.queue_items.iter().map(|item| item.state.as_str()));
            let run = runs_by_task.get(&task.id);
            json!({
                "task": task.id,
                "title": task.title,
                "status": status,
                "run": run.map(|(run, _)| run),
                "run_status": run.map(|(_, state)| run_state_name(*state)),
                "queue_items": task.queue_items
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"project": project, "works": works}))
}

async fn work_status(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    task: &str,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let task = parse_id::<TaskId>(task, "task")?;
    let work = match runtime.work_snapshot(project, task, 500).await {
        Ok(work) => work,
        Err(crate::RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => {
            return Err(CliError("work was not found in this project".into()));
        }
        Err(error) => return Err(error.into()),
    };
    let run_snapshot = runtime.startup_snapshot(project, STARTUP_LIMIT).await?;
    let latest_run = run_snapshot
        .runs
        .iter()
        .rev()
        .find(|record| record.context.task == task);
    let status = if let Some(pending) = work
        .obligations
        .iter()
        .find(|item| item.state == hull_store::QueueItemState::Pending)
    {
        if pending.blocked_reason.is_some() {
            "blocked"
        } else {
            "queued"
        }
    } else {
        task_status(work.obligations.iter().map(|item| match item.state {
            hull_store::QueueItemState::Completed => "completed",
            hull_store::QueueItemState::Cancelled => "cancelled",
            hull_store::QueueItemState::HandedOff => "handed_off",
            hull_store::QueueItemState::Pending => "pending",
        }))
    };
    Ok(json!({
        "project": project,
        "task": work.task,
        "scope": work.scope,
        "title": work.title,
        "outcome": work.outcome,
        "done_condition": work.done_condition,
        "revision": work.revision,
        "status": status,
        "run": latest_run.map(|record| record.context.run),
        "run_status": latest_run.map(|record| run_state_name(record.state)),
        "obligations": work.obligations,
        "evidence": work.evidence,
        "acceptance": work.acceptance
    }))
}

fn run_state_name(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted => "interrupted",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Uncertain => "uncertain",
    }
}

fn task_title(prompt: &str) -> String {
    let first_line = prompt.lines().next().unwrap_or(prompt).trim();
    let mut title = first_line.chars().take(96).collect::<String>();
    if prompt.lines().count() > 1 || first_line.chars().count() > 96 {
        title.push('…');
    }
    title
}

fn task_status<'a>(states: impl Iterator<Item = &'a str>) -> &'static str {
    let states = states.collect::<Vec<_>>();
    if states.is_empty() {
        "unknown"
    } else if states.contains(&"pending") {
        "queued"
    } else if states.contains(&"handed_off") {
        "handed_off"
    } else if states.contains(&"cancelled") {
        "cancelled"
    } else {
        "completed"
    }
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
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    if !snapshot.seats.iter().any(|entry| entry.seat == seat) {
        return Err(CliError("seat was not found in this project".into()));
    }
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
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let Some(run) = (match seat.current_run {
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

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn send(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &Path,
    seat_id: &str,
    text: &str,
    route_id: Option<&str>,
    source_path: Option<&Path>,
    effort_override: Option<ProviderEffort>,
    max_output_tokens_override: Option<u32>,
    persist_held_delivery: bool,
) -> Result<Value, CliError> {
    let message = message_for_send(runtime, project, text).await?;
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let ViewAvailability::Available(generation) = seat.generation else {
        return Err(CliError(
            "seat generation is unknown; refresh the seat projection".into(),
        ));
    };
    let ViewAvailability::Available(control_revision) = seat.delivery.control_revision else {
        return Err(CliError("seat control revision is unknown".into()));
    };
    let now = Timestamp::now();
    let human_control = runtime
        .human_control_lease(project, seat_id, now)
        .await?
        .is_some();
    let held_reason = if human_control {
        Some(HeldDeliveryReason::HumanControlActive)
    } else {
        match seat.delivery.desired_policy {
            ViewAvailability::Available(DeliveryPolicy::Paused) => {
                Some(HeldDeliveryReason::DeliveryPaused)
            }
            ViewAvailability::Available(DeliveryPolicy::Automatic) => None,
            _ => Some(HeldDeliveryReason::ControlStateUnknown),
        }
    };
    let command = CommandId::new();
    if held_reason.is_some() && !persist_held_delivery {
        return Err(CliError(
            "pipe mode cannot continue while delivery is paused or human control is active".into(),
        ));
    }
    if let Some(reason) = held_reason {
        let delivery = HeldDeliveryId::new();
        let relative = ProjectRelativePath::new(format!("cli/held/{delivery}.json"))
            .map_err(|error| CliError(error.to_string()))?;
        let bytes = serde_json::to_vec(&message).map_err(json_error)?;
        let destination = artifact_root.join(relative.as_str());
        let parent = destination
            .parent()
            .ok_or_else(|| CliError("held message path has no parent".into()))?;
        let parent = parent.to_path_buf();
        runtime
            .blocking_call(move || Ok(fs::create_dir_all(parent)))
            .await?
            .map_err(|error| CliError(format!("create held message directory: {error}")))?;
        let (bytes, write_result) = runtime
            .blocking_call(move || {
                let result = fs::write(destination, &bytes);
                Ok((bytes, result))
            })
            .await?;
        write_result.map_err(|error| CliError(format!("persist held message: {error}")))?;
        let payload = ArtifactRef {
            path: relative,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".to_owned()),
        };
        runtime
            .record_held_delivery(
                command,
                HeldDeliveryInput {
                    id: delivery,
                    project,
                    seat: seat_id,
                    expected_generation: generation,
                    source: HeldDeliverySource {
                        actor: Actor::User,
                        command,
                    },
                    payload,
                    reason,
                    expected_control_revision: control_revision,
                },
            )
            .await?;
        return Ok(
            json!({ "seat": seat_id, "held": true, "delivery": delivery, "reason": reason }),
        );
    }
    let data_dir = artifact_root
        .parent()
        .ok_or_else(|| CliError("artifact directory has no data directory".into()))?
        .to_path_buf();
    let route_config = runtime
        .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
        .await?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
    let route_id = route_id
        .map(str::to_owned)
        .or_else(|| {
            route_config
                .default_route
                .map(|route| route.as_str().to_owned())
        })
        .ok_or_else(|| {
            CliError("send needs a default route in provider-routes.json or --route ID".into())
        })?;
    let route = hull_providers::RouteId::from(route_id.as_str());
    let defaults = route_config
        .request_defaults
        .iter()
        .find(|(configured_route, _)| configured_route == &route)
        .map(|(_, defaults)| *defaults)
        .unwrap_or_default();
    let effort = effort_override.or(defaults.effort);
    let max_output_tokens = max_output_tokens_override.or(defaults.max_output_tokens);
    let source_revision = if let Some(source_path) = source_path {
        let source_display = source_path.display().to_string();
        let source_path_buf = source_path.to_path_buf();
        let source = runtime
            .blocking_call(move || Ok(fs::read(source_path_buf)))
            .await?
            .map_err(|error| CliError(format!("read route source {source_display}: {error}")))?;
        let source_relative = source_path
            .to_str()
            .ok_or_else(|| CliError("route source path must be UTF-8".into()))?;
        SourceRevision::new(
            ProjectRelativePath::new(source_relative)
                .map_err(|error| CliError(error.to_string()))?,
            ContentHash::sha256(&source),
        )
    } else {
        route_config.route_source.ok_or_else(|| {
            CliError(
                "send needs a default route source in provider-routes.json or --source FILE".into(),
            )
        })?
    };
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: command,
            project,
            task,
            title: text
                .lines()
                .next()
                .unwrap_or("CLI request")
                .chars()
                .take(160)
                .collect(),
            queue_item: hull_core::QueueItemId::new(),
            owner: seat_id,
        })
        .await?;
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?,
            owner: seat_id,
            route,
            route_source: source_revision,
            messages: vec![message],
            max_output_tokens,
            effort,
        })
        .await?;
    Ok(json!({ "seat": seat_id, "task": task, "run": run, "held": false, "completed": true }))
}

async fn message_for_send(
    runtime: &Runtime,
    project: ProjectId,
    text: &str,
) -> Result<Message, CliError> {
    if !text.trim_start().starts_with('/') {
        return Ok(Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        ));
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    let registry = runtime.command_registry(project, home.as_deref()).await?;
    let invocation = registry
        .parse(text)
        .map_err(|error| CliError(error.to_string()))?
        .ok_or_else(|| CliError("slash command could not be parsed".to_owned()))?;
    if invocation.entry.kind == crate::commands::CommandKind::BuiltIn {
        return Err(CliError(format!(
            "built-in command /{} is available from the app command palette, not seat send",
            invocation.entry.name
        )));
    }
    let expanded = registry
        .expand(&invocation, registry.project_root())
        .map_err(|error| CliError(error.to_string()))?;
    Ok(Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: expanded.instruction_layer,
            },
            ContentBlock::Text {
                text: expanded.original_message,
            },
        ],
    ))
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
    let continuation_wake = matches!(
        &answer.payload,
        DecisionResponsePayload::ResolveBlock { .. }
    )
    .then(WakeId::new);
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer,
            fence: None,
            continuation_wake,
        }))
        .await?;
    Ok(json!({ "decision": decision_id, "answered": true }))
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
    use crate::{RuntimeCommand, ShutdownMode};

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

    #[tokio::test]
    async fn mission_commands_create_slice_and_list_from_runtime_events() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            crate::host_provider_routes_path(directory.path()),
            r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
        )
        .unwrap();
        let (runtime, project) = open_runtime(directory.path()).await.unwrap();
        let artifacts = directory.path().join("artifacts");
        let created = execute(
            &runtime,
            project,
            &artifacts,
            &CliCommand::MissionCreate {
                name: "Slice 05".into(),
            },
        )
        .await
        .unwrap();
        let mission = created["mission"].as_str().unwrap().to_owned();
        let created_slice = execute(
            &runtime,
            project,
            &artifacts,
            &CliCommand::MissionSlice {
                mission: mission.clone(),
                name: "CLI commands".into(),
            },
        )
        .await
        .unwrap();
        let listed = execute(&runtime, project, &artifacts, &CliCommand::MissionList)
            .await
            .unwrap();
        assert_eq!(listed["missions"][0]["id"], mission);
        assert_eq!(
            listed["missions"][0]["slices"][0]["id"],
            created_slice["slice"]
        );
        assert_eq!(listed["missions"][0]["slices"][0]["name"], "CLI commands");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
