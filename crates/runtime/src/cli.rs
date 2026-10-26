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
    fs::File,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    DecisionInboxFilter, DecisionReadContext, Runtime, RuntimeCommand, ShutdownMode,
    eligible_seat_ids,
};

const ROSTER_LIMIT: usize = 500;
const PROJECT_LIST_LIMIT: usize = 500;
const TRANSCRIPT_PAGE_LIMIT: usize = 100;
const TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;
const TRANSCRIPT_MAX_PAGES: usize = 100;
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

/// Parses the small, stable command grammar without adding an argument-parsing dependency.
///
/// # Errors
/// Returns an error when arguments do not match the command grammar.
pub fn parse_args(args: &[String]) -> Result<CliRequest, CliError> {
    let mut args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let json_output = args.contains(&"--json");
    args.retain(|arg| *arg != "--json");
    let command = if args.first() == Some(&"-p") {
        if json_output {
            return Err(CliError(
                "pipe mode uses --output-format stream-json instead of --json".into(),
            ));
        }
        parse_pipe_args(&args[1..])?
    } else {
        match args.as_slice() {
            ["run"] => CliCommand::Run {
                idle_after_seconds: None,
            },
            ["run", "--idle-after-seconds", seconds] => CliCommand::Run {
                idle_after_seconds: Some(parse_u64(seconds, "idle-after-seconds")?),
            },
            ["status"] => CliCommand::Status,
            ["seats"] => CliCommand::Seats,
            ["projects"] => CliCommand::Projects,
            ["mission", "create", name] => CliCommand::MissionCreate {
                name: (*name).to_owned(),
            },
            ["mission", "list"] => CliCommand::MissionList,
            ["mission", "slice", mission, name] => CliCommand::MissionSlice {
                mission: (*mission).to_owned(),
                name: (*name).to_owned(),
            },
            ["work", "create", rest @ ..] => parse_work_create(rest)?,
            ["work", "list", rest @ ..] => parse_work_list(rest)?,
            ["work", "status", rest @ ..] => parse_work_status(rest)?,
            ["routine", "create", definition] => CliCommand::RoutineCreate {
                definition: PathBuf::from(definition),
            },
            ["routine", "list"] => CliCommand::RoutineList,
            ["routine", "pause", routine] => CliCommand::RoutinePause {
                routine: (*routine).to_owned(),
            },
            ["routine", "run-now", routine] => CliCommand::RoutineRunNow {
                routine: (*routine).to_owned(),
            },
            ["inbox"] => CliCommand::Inbox,
            ["inbox", "answer", decision, option] => CliCommand::InboxAnswer {
                decision: (*decision).to_owned(),
                option: (*option).to_owned(),
                response: None,
            },
            ["inbox", "answer", decision, option, response] => CliCommand::InboxAnswer {
                decision: (*decision).to_owned(),
                option: (*option).to_owned(),
                response: Some((*response).to_owned()),
            },
            ["seat", seat, "transcript"] => CliCommand::SeatTranscript {
                seat: (*seat).to_owned(),
            },
            ["seat", seat, "stop"] => CliCommand::SeatStop {
                seat: (*seat).to_owned(),
            },
            ["seat", seat, "undo"] => CliCommand::SeatUndo {
                seat: (*seat).to_owned(),
            },
            ["seat", seat, "turn-limit", "unlimited"] => CliCommand::SeatTurnLimit {
                seat: (*seat).to_owned(),
                limit: Some(SeatTurnLimit::Unlimited),
            },
            ["seat", seat, "turn-limit", "default"] => CliCommand::SeatTurnLimit {
                seat: (*seat).to_owned(),
                limit: None,
            },
            ["seat", seat, "turn-limit", rounds] => {
                let rounds = rounds
                    .parse::<usize>()
                    .ok()
                    .filter(|rounds| *rounds > 0)
                    .ok_or_else(|| {
                        CliError(
                            "turn-limit must be a positive integer, `unlimited`, or `default`"
                                .into(),
                        )
                    })?;
                CliCommand::SeatTurnLimit {
                    seat: (*seat).to_owned(),
                    limit: Some(SeatTurnLimit::Limited(rounds)),
                }
            }
            ["seat", seat, "send", rest @ ..] => parse_seat_send(seat, rest)?,
            _ => return Err(CliError(usage().to_owned())),
        }
    };
    Ok(CliRequest {
        json: json_output,
        command,
    })
}

fn parse_work_create(args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut seat, mut project, mut prompt) = (None, None, None);
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        if option.starts_with("--") {
            let value = args
                .get(index + 1)
                .ok_or_else(|| CliError(usage().to_owned()))?;
            let target = match option {
                "--seat" => &mut seat,
                "--project" => &mut project,
                _ => return Err(CliError(usage().to_owned())),
            };
            if target.replace((*value).to_owned()).is_some() {
                return Err(CliError(usage().to_owned()));
            }
            index += 2;
        } else if prompt.replace(option.to_owned()).is_none() {
            index += 1;
        } else {
            return Err(CliError(usage().to_owned()));
        }
    }
    let prompt = prompt
        .filter(|prompt| !prompt.trim().is_empty())
        .ok_or_else(|| CliError("work prompt must not be empty".into()))?;
    Ok(CliCommand::WorkCreate {
        seat,
        project,
        prompt,
    })
}

fn parse_work_list(args: &[&str]) -> Result<CliCommand, CliError> {
    let project = match args {
        [] => None,
        ["--project", project] => Some((*project).to_owned()),
        _ => return Err(CliError(usage().to_owned())),
    };
    Ok(CliCommand::WorkList { project })
}

fn parse_work_status(args: &[&str]) -> Result<CliCommand, CliError> {
    let (task, project) = match args {
        [task] => ((*task).to_owned(), None),
        [task, "--project", project] => ((*task).to_owned(), Some((*project).to_owned())),
        _ => return Err(CliError(usage().to_owned())),
    };
    Ok(CliCommand::WorkStatus { task, project })
}

fn parse_pipe_args(args: &[&str]) -> Result<CliCommand, CliError> {
    let mut prompt = None;
    let mut output_format = PipeOutputFormat::Text;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
            "--output-format" if index + 1 < args.len() => {
                if output_format != PipeOutputFormat::Text || args[index + 1] != "stream-json" {
                    return Err(CliError("output format must be stream-json".into()));
                }
                output_format = PipeOutputFormat::StreamJson;
                index += 2;
            }
            value if value.starts_with('-') => return Err(CliError(usage().to_owned())),
            value if prompt.is_none() => {
                prompt = Some(value.to_owned());
                index += 1;
            }
            _ => return Err(CliError(usage().to_owned())),
        }
    }
    Ok(CliCommand::Pipe {
        prompt,
        output_format,
    })
}

fn parse_seat_send(seat: &str, args: &[&str]) -> Result<CliCommand, CliError> {
    let (mut route, mut source, mut effort, mut max_output_tokens) = (None, None, None, None);
    let mut text = None;
    let mut index = 0;
    while index < args.len() {
        let option = args[index];
        if !option.starts_with("--") {
            if text.replace(option).is_some() {
                return Err(CliError(usage().to_owned()));
            }
            index += 1;
            continue;
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| CliError(usage().to_owned()))?;
        match option {
            "--route" if route.is_none() => route = Some((*value).to_owned()),
            "--source" if source.is_none() => source = Some(PathBuf::from(value)),
            "--effort" if effort.is_none() => {
                effort =
                    Some(value.parse().map_err(|()| {
                        CliError("effort must be one of low, medium, or high".into())
                    })?);
            }
            "--max-output-tokens" if max_output_tokens.is_none() => {
                let parsed = value
                    .parse::<u32>()
                    .map_err(|_| CliError("max-output-tokens must be a positive integer".into()))?;
                if parsed == 0 {
                    return Err(CliError(
                        "max-output-tokens must be a positive integer".into(),
                    ));
                }
                max_output_tokens = Some(parsed);
            }
            _ => return Err(CliError(usage().to_owned())),
        }
        index += 2;
    }
    let text = text.ok_or_else(|| CliError(usage().to_owned()))?;
    Ok(CliCommand::SeatSend {
        seat: seat.to_owned(),
        text: text.to_owned(),
        route,
        source,
        effort,
        max_output_tokens,
    })
}

fn parse_u64(value: &str, label: &str) -> Result<u64, CliError> {
    value
        .parse()
        .map_err(|_| CliError(format!("{label} must be a non-negative integer")))
}

#[must_use]
pub fn usage() -> &'static str {
    "Usage: hull [--json] -p [PROMPT] [--output-format stream-json] | run [--idle-after-seconds N] | status | seats | seat ID transcript | seat ID send [--route ID] [--source FILE] [--effort LEVEL] [--max-output-tokens N] TEXT | seat ID stop | seat ID undo | seat ID turn-limit N|unlimited|default | projects | mission create NAME | mission list | mission slice MISSION_ID NAME | work create [--seat ID] [--project ID] PROMPT | work list [--project ID] | work status TASK_ID [--project ID] | routine create DEFINITION.json | routine list | routine pause ROUTINE_ID | routine run-now ROUTINE_ID | inbox [answer DECISION OPTION [RESPONSE]]"
}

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
        CliCommand::SeatTranscript { seat } => transcript(runtime, project, seat).await,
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

async fn transcript(
    runtime: &Runtime,
    project: ProjectId,
    seat_id: &str,
) -> Result<Value, CliError> {
    let seat_id = parse_id::<SeatId>(seat_id, "seat")?;
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let seat = snapshot
        .seats
        .iter()
        .find(|seat| seat.seat == seat_id)
        .ok_or_else(|| CliError("seat was not found in this project".into()))?;
    let active_run = match seat.current_run {
        ViewAvailability::Available(run) => run,
        _ => None,
    };
    let run = match active_run {
        Some(run) => Some(run),
        None => runtime
            .startup_snapshot(project, STARTUP_LIMIT)
            .await?
            .runs
            .into_iter()
            .rev()
            .find(|record| record.context.owner.seat == seat_id)
            .map(|record| record.context.run),
    };
    let Some(run) = run else {
        return Ok(
            json!({ "project": project, "seat": seat_id, "messages": [], "next_cursor": null }),
        );
    };
    let mut cursor = None;
    let mut pages = Vec::new();
    for _ in 0..TRANSCRIPT_MAX_PAGES {
        let page = runtime
            .transcript_content_page(
                project,
                run,
                cursor,
                TRANSCRIPT_PAGE_LIMIT,
                TRANSCRIPT_PAGE_BYTES,
            )
            .await?;
        cursor = page.next_cursor;
        let is_done = cursor.is_none();
        pages.extend(page.blocks);
        if is_done {
            break;
        }
    }
    let next_cursor = cursor;
    Ok(
        json!({ "project": project, "seat": seat_id, "run": run, "messages": pages, "next_cursor": next_cursor }),
    )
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

/// Runs one prompt to completion on the dedicated CLI seat and returns only transcript content.
///
/// # Errors
/// Returns an error when the seat, provider route, generation, or transcript cannot be read.
pub async fn run_pipe_prompt(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    artifact_root: &Path,
    prompt: &str,
) -> Result<Value, CliError> {
    let data_dir = data_dir.to_path_buf();
    let route_config = runtime
        .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
        .await?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
    let default_route = route_config.default_route.as_ref().ok_or_else(|| {
        CliError("send needs a default route in provider-routes.json or --route ID".into())
    })?;
    let summary = route_config
        .route_summaries
        .iter()
        .find(|summary| &summary.id == default_route)
        .ok_or_else(|| CliError("the default provider route is not available".into()))?;
    if !summary.has_credential_metadata {
        return Err(CliError(format!(
            "Sign in to {} to start work.",
            summary.provider_name
        )));
    }
    if route_config.route_source.is_none() {
        return Err(CliError(
            "send needs a default route source in provider-routes.json or --source FILE".into(),
        ));
    }
    let receipt = runtime
        .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
            request_id: CommandId::new(),
            project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await?;
    let seat = receipt.seat;
    let before_usage = pipe_seat_usage(runtime, project, seat).await?;
    let submitted = Box::pin(send(
        runtime,
        project,
        artifact_root,
        &seat.to_string(),
        prompt,
        None,
        None,
        None,
        None,
        false,
    ))
    .await?;
    if submitted["held"] == true {
        return Err(CliError(
            "the Hull CLI seat is under human control; hand it back before using pipe mode".into(),
        ));
    }
    let run = parse_id::<RunId>(
        submitted["run"]
            .as_str()
            .ok_or_else(|| CliError("pipe run did not return a run ID".into()))?,
        "run",
    )?;
    let (answer, assistant_messages) = pipe_assistant_transcript(runtime, project, run).await?;
    let after_usage = pipe_seat_usage(runtime, project, seat).await?;
    let usage = usage_delta(&before_usage, &after_usage);
    let provider_usage = provider_usage_events(runtime.provider_usage_snapshot()?);
    let mut events = vec![json!({"type": "turn.started", "run": run})];
    events.extend(assistant_messages);
    events.push(json!({
        "type": "turn.completed",
        "run": run,
        "usage": usage["tokens"],
        "cost": usage["costs"],
        "provider_usage": provider_usage,
    }));
    Ok(json!({"run": run, "answer": answer, "usage": usage, "events": events}))
}

async fn pipe_assistant_transcript(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
) -> Result<(String, Vec<Value>), CliError> {
    let mut cursor = None;
    let mut assistant_messages = Vec::new();
    for _ in 0..TRANSCRIPT_MAX_PAGES {
        let page = runtime
            .transcript_content_page(
                project,
                run,
                cursor,
                TRANSCRIPT_PAGE_LIMIT,
                TRANSCRIPT_PAGE_BYTES,
            )
            .await?;
        cursor = page.next_cursor;
        for block in page.blocks {
            if block.message.role() != Role::Assistant {
                continue;
            }
            let mut message_text = String::new();
            for content in block.message.content() {
                match content {
                    ContentBlock::Text { text } => message_text.push_str(text),
                    ContentBlock::ToolCall(call) => assistant_messages.push(json!({
                        "type": "tool_call",
                        "name": call.name(),
                        "arguments": call.arguments(),
                    })),
                    ContentBlock::Image { .. } | ContentBlock::ToolResult(_) => {}
                }
            }
            if !message_text.is_empty() {
                assistant_messages.push(json!({"type": "message", "text": message_text}));
            }
        }
        if cursor.is_none() {
            break;
        }
    }
    let answer = assistant_messages
        .iter()
        .rev()
        .find(|event| event["type"] == "message")
        .and_then(|event| event["text"].as_str())
        .ok_or_else(|| CliError("the run completed without an assistant text response".into()))?
        .to_owned();
    Ok((answer, assistant_messages))
}

/// Process-wide guard for the one-shot `hull -p` command.
pub struct PipeRunLock(File);

impl PipeRunLock {
    /// Acquires the lock before the Store is opened.
    ///
    /// # Errors
    /// Returns a friendly contention error when another `hull -p` process owns the lock.
    pub fn acquire(data_dir: &Path) -> Result<Self, CliError> {
        fs::create_dir_all(data_dir)
            .map_err(|error| CliError(format!("create data directory: {error}")))?;
        let path = data_dir.join("pipe-run.lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| CliError(format!("open pipe-mode lock: {error}")))?;
        // flock is released by the kernel if the process exits or is killed.
        // Keeping the lock file avoids stale lock files after SIGKILL.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result == -1 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                return Err(CliError(
                    "another hull -p command is already running".into(),
                ));
            }
            return Err(CliError(format!("lock pipe-mode run: {error}")));
        }
        Ok(Self(file))
    }
}

impl Drop for PipeRunLock {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

async fn pipe_seat_usage(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
) -> Result<Value, CliError> {
    let snapshot = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
    let row = snapshot
        .seats
        .iter()
        .find(|row| row.seat == seat)
        .ok_or_else(|| CliError("pipe seat is missing from the project roster".into()))?;
    serde_json::to_value(&row.usage).map_err(json_error)
}

fn usage_delta(before: &Value, after: &Value) -> Value {
    let before_usage = &before["value"];
    let after_usage = &after["value"];
    if before["availability"] != "available" || after["availability"] != "available" {
        return json!({
            "status": null,
            "token_coverage": null,
            "tokens": null,
            "cost_coverage": null,
            "costs": [],
        });
    }
    let before_tokens = &before_usage["tokens"];
    let after_tokens = &after_usage["tokens"];
    let token_fields = ["input", "output", "cache_read", "cache_write"];
    let tokens = if after_tokens.is_object() {
        let mut delta = serde_json::Map::new();
        for field in token_fields {
            if let Some(value) = after_tokens[field].as_u64() {
                let previous = before_tokens[field].as_u64().unwrap_or_default();
                delta.insert(field.into(), json!(value.saturating_sub(previous)));
            }
        }
        Value::Object(delta)
    } else {
        Value::Null
    };
    let before_costs = before_usage["costs"].as_array();
    let costs = after_usage["costs"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let currency = item["currency"].clone();
                    let previous = before_costs
                        .and_then(|items| items.iter().find(|old| old["currency"] == currency))
                        .and_then(|old| old["micros"].as_u64())
                        .unwrap_or_default();
                    json!({
                        "currency": currency,
                        "micros": item["micros"].as_u64().unwrap_or_default().saturating_sub(previous),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "status": after_usage["status"],
        "token_coverage": after_usage["token_coverage"],
        "tokens": tokens,
        "cost_coverage": after_usage["cost_coverage"],
        "costs": costs,
    })
}

/// Resolves a prompt argument and optional piped context into the provider input.
///
/// # Errors
/// Returns an error when both sources are empty.
pub fn resolve_pipe_input(prompt: Option<&str>, stdin: &str) -> Result<String, CliError> {
    let stdin = stdin.trim();
    match (
        prompt.map(str::trim).filter(|value| !value.is_empty()),
        stdin.is_empty(),
    ) {
        (Some(prompt), false) => Ok(format!("Context from stdin:\n{stdin}\n\n{prompt}")),
        (Some(prompt), true) => Ok(prompt.to_owned()),
        (None, false) => Ok(stdin.to_owned()),
        (None, true) => Err(CliError(
            "pipe mode needs a prompt argument or stdin".into(),
        )),
    }
}

/// Formats one event as a JSONL stream record.
///
/// # Errors
/// Returns an error when the event cannot be serialized as JSON.
pub fn render_stream_event(event: &Value) -> Result<String, CliError> {
    serde_json::to_string(event).map_err(json_error)
}

/// Runs the Runtime headlessly, reconsiders due wakes and lifecycle state, and shuts down cleanly
/// when interrupted. A zero idle timeout leaves shutdown disabled.
///
/// # Errors
/// Returns an error when Runtime startup, lifecycle reconciliation, or shutdown fails.
pub async fn run_foreground(
    runtime: &Runtime,
    project: ProjectId,
    data_dir: &Path,
    idle_after_seconds: Option<u64>,
) -> Result<(), CliError> {
    let host_routes = crate::load_host_provider_routes(data_dir)
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
    runtime.reconcile_startup(project, STARTUP_LIMIT).await?;
    runtime.start_routine_scheduler()?;
    let holder = format!("hull-cli-{}", std::process::id());
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("hull-cli/lifecycle")
            .map_err(|error| CliError(error.to_string()))?,
        ContentHash::sha256(b"hull-cli-lifecycle-v1"),
    );
    let idle_policy = crate::lifecycle::IdlePolicy {
        enabled: idle_after_seconds.is_some_and(|seconds| seconds > 0),
        idle_after: chrono::Duration::seconds(
            i64::try_from(idle_after_seconds.unwrap_or_default()).unwrap_or(i64::MAX),
        ),
    };
    let run_result = 'run: loop {
        tokio::select! {
            signal = tokio::signal::ctrl_c() => {
                if let Err(error) = signal {
                    break Err(CliError(format!("wait for interrupt: {error}")));
                }
                break Ok(());
            }
            () = tokio::time::sleep(Duration::from_secs(5)) => {
                let now = runtime.scheduler_now()?;
                let snapshot = match runtime.startup_snapshot(project, STARTUP_LIMIT).await {
                    Ok(snapshot) => snapshot,
                    Err(error) => break Err(error.into()),
                };
                let due_wakes = match runtime.pending_wakes_due(project, now, ROSTER_LIMIT).await {
                    Ok(wakes) => wakes,
                    Err(error) => break Err(error.into()),
                };
                if let (Some(route), Some(route_source)) = (
                    host_routes.default_route.as_ref(),
                    host_routes.route_source.as_ref(),
                ) {
                    for wake in due_wakes {
                        let expires_at = Timestamp::from_utc(
                            now.as_utc() + chrono::Duration::seconds(crate::OWNER_LEASE_SECONDS),
                        );
                        if let Err(error) = runtime
                            .dispatch_wake(crate::WakeDispatchInput {
                                project,
                                wake,
                                claim_command_id: CommandId::new(),
                                generate_command_id: CommandId::new(),
                                holder: holder.clone(),
                                now,
                                expires_at,
                                route: route.clone(),
                                route_source: route_source.clone(),
                                effort: host_routes
                                    .request_defaults
                                    .iter()
                                    .find(|(configured_route, _)| configured_route == route)
                                    .and_then(|(_, defaults)| defaults.effort),
                                max_output_tokens: host_routes
                                    .request_defaults
                                    .iter()
                                    .find(|(configured_route, _)| configured_route == route)
                                    .and_then(|(_, defaults)| defaults.max_output_tokens),
                            })
                            .await
                        {
                            break 'run Err(error.into());
                        }
                    }
                }
                if idle_policy.enabled {
                    for seat in snapshot.seats {
                        let expires = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(30));
                        let Ok(lease) = runtime
                            .acquire_owner(seat.seat, holder.clone(), expires)
                            .await
                        else {
                            continue;
                        };
                        let decision = runtime.reconcile_seat_idle(
                            CommandId::new(), project, seat.seat, lease.fence,
                            source_revision.clone(), now, Some(seat.last_activity_utc),
                            idle_policy, STARTUP_LIMIT,
                        ).await;
                        if matches!(decision, Ok(crate::lifecycle::IdleDecision::Dormant)) {
                            let _ = runtime.release_owner(lease.fence, holder.clone()).await;
                        }
                    }
                }
            }
        }
    };
    let shutdown = runtime.shutdown(ShutdownMode::Drain).await;
    run_result?;
    shutdown?;
    Ok(())
}

/// Serializes command output as JSON or a readable pretty-printed value.
///
/// # Errors
/// Returns an error when serialization fails.
pub fn render_output(value: &Value, json_output: bool) -> Result<String, CliError> {
    if json_output {
        serde_json::to_string(value).map_err(json_error)
    } else {
        serde_json::to_string_pretty(value).map_err(json_error)
    }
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

    #[test]
    fn parser_accepts_seat_turn_limit_modes_and_rejects_zero() {
        let parse = |limit: &str| {
            parse_args(&[
                "seat".into(),
                "seat-id".into(),
                "turn-limit".into(),
                limit.into(),
            ])
            .unwrap()
            .command
        };
        assert_eq!(
            parse("7"),
            CliCommand::SeatTurnLimit {
                seat: "seat-id".into(),
                limit: Some(SeatTurnLimit::Limited(7)),
            }
        );
        assert_eq!(
            parse("unlimited"),
            CliCommand::SeatTurnLimit {
                seat: "seat-id".into(),
                limit: Some(SeatTurnLimit::Unlimited),
            }
        );
        assert_eq!(
            parse("default"),
            CliCommand::SeatTurnLimit {
                seat: "seat-id".into(),
                limit: None,
            }
        );
        let zero = ["seat", "seat-id", "turn-limit", "0"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(parse_args(&zero).is_err());
    }

    #[test]
    fn parser_accepts_json_in_any_position_and_parses_send_configuration() {
        let request = parse_args(&[
            "seat".into(),
            "seat-id".into(),
            "send".into(),
            "--route".into(),
            "provider-route".into(),
            "--source".into(),
            "routes.toml".into(),
            "--effort".into(),
            "low".into(),
            "--max-output-tokens".into(),
            "64".into(),
            "hello".into(),
            "--json".into(),
        ])
        .unwrap();
        assert!(request.json);
        assert_eq!(
            request.command,
            CliCommand::SeatSend {
                seat: "seat-id".into(),
                text: "hello".into(),
                route: Some("provider-route".into()),
                source: Some(PathBuf::from("routes.toml")),
                effort: Some(ProviderEffort::Low),
                max_output_tokens: Some(64),
            }
        );
    }

    #[test]
    fn parser_leaves_send_route_selection_to_host_configuration() {
        let request = parse_args(&[
            "seat".into(),
            "seat-id".into(),
            "send".into(),
            "hello".into(),
        ])
        .unwrap();
        assert_eq!(
            request.command,
            CliCommand::SeatSend {
                seat: "seat-id".into(),
                text: "hello".into(),
                route: None,
                source: None,
                effort: None,
                max_output_tokens: None,
            }
        );
    }

    #[test]
    fn parser_rejects_zero_output_cap_and_unknown_effort() {
        for args in [
            vec!["seat", "seat-id", "send", "--max-output-tokens", "0", "hi"],
            vec!["seat", "seat-id", "send", "--effort", "extreme", "hi"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_args(&args).is_err());
        }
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
    fn parser_accepts_seat_undo_command() {
        assert_eq!(
            parse_args(&["seat".into(), "seat-id".into(), "undo".into()])
                .unwrap()
                .command,
            CliCommand::SeatUndo {
                seat: "seat-id".into()
            }
        );
    }

    #[test]
    fn parser_rejects_unknown_commands_with_usage() {
        let error = parse_args(&["unknown".into()]).unwrap_err();
        assert!(error.0.contains("Usage: hull"));
    }

    #[test]
    fn pipe_parser_accepts_prompt_and_jsonl_and_rejects_conflicting_formats() {
        let parsed = parse_args(&[
            "-p".into(),
            "summarize".into(),
            "--output-format".into(),
            "stream-json".into(),
        ])
        .unwrap();
        assert_eq!(
            parsed.command,
            CliCommand::Pipe {
                prompt: Some("summarize".into()),
                output_format: PipeOutputFormat::StreamJson,
            }
        );
        assert!(parse_args(&["-p".into(), "--output-format".into(), "text".into(),]).is_err());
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
    fn parser_accepts_mission_create_list_and_slice_commands() {
        assert_eq!(
            parse_args(&["mission".into(), "create".into(), "Slice 05".into()])
                .unwrap()
                .command,
            CliCommand::MissionCreate {
                name: "Slice 05".into()
            }
        );
        assert_eq!(
            parse_args(&["mission".into(), "list".into()])
                .unwrap()
                .command,
            CliCommand::MissionList
        );
        assert_eq!(
            parse_args(&[
                "mission".into(),
                "slice".into(),
                "mission-id".into(),
                "Build CLI".into()
            ])
            .unwrap()
            .command,
            CliCommand::MissionSlice {
                mission: "mission-id".into(),
                name: "Build CLI".into()
            }
        );
    }

    #[test]
    fn parser_accepts_work_commands_with_auto_or_explicit_assignment() {
        let auto = parse_args(&[
            "work".into(),
            "create".into(),
            "--project".into(),
            "project-id".into(),
            "A queued task".into(),
        ])
        .unwrap();
        assert_eq!(
            auto.command,
            CliCommand::WorkCreate {
                seat: None,
                project: Some("project-id".into()),
                prompt: "A queued task".into(),
            }
        );
        let explicit = parse_args(&[
            "work".into(),
            "create".into(),
            "--seat".into(),
            "seat-id".into(),
            "A queued task".into(),
        ])
        .unwrap();
        assert_eq!(
            explicit.command,
            CliCommand::WorkCreate {
                seat: Some("seat-id".into()),
                project: None,
                prompt: "A queued task".into(),
            }
        );
        assert!(parse_args(&["work".into(), "list".into()]).is_ok());
        assert!(parse_args(&["work".into(), "status".into(), "task-id".into()]).is_ok());
    }

    #[test]
    fn parser_accepts_routine_create_list_pause_and_run_now_commands() {
        let cases = [
            (
                vec!["routine", "create", "routine.json"],
                CliCommand::RoutineCreate {
                    definition: PathBuf::from("routine.json"),
                },
            ),
            (vec!["routine", "list"], CliCommand::RoutineList),
            (
                vec!["routine", "pause", "routine-id"],
                CliCommand::RoutinePause {
                    routine: "routine-id".into(),
                },
            ),
            (
                vec!["routine", "run-now", "routine-id"],
                CliCommand::RoutineRunNow {
                    routine: "routine-id".into(),
                },
            ),
        ];
        for (args, expected) in cases {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(parse_args(&args).unwrap().command, expected);
        }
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
