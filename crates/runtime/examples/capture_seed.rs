//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. The Project Home mode writes a synthetic named project with seats,
//! active work and open questions. Its loading/error capture states are injected only by the
//! offscreen-capture app and are not Runtime-backed failures.

#[path = "capture_seed/root_preflight.rs"]
mod root_preflight;

use hull_core::{
    Actor, AttemptId, AwayIntervalId, BlockedWorkContext, CommandId, ContentBlock, ContentHash,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, Message, MessageId, MissionId, PodId,
    PresenceMode, ProjectId, ProjectRelativePath, QueueItemId, Role, RunId, RunState, Scope,
    SeatId, SetPresenceInput, SliceId, SourceRevision, TaskId, Timestamp, TodoItem, TodoItemId,
    TodoPlanContent, TodoStatus, ToolCallId, ToolOutcome, ToolResult,
};
use hull_runtime::{
    CreateMissionInput, CreatePodInput, CreateSliceInput, ProjectLeadState, Runtime,
    RuntimeCommand, SetSeatPodInput, ShutdownMode,
};
use hull_store::{
    AdvanceDecisionRouteInput, CreateDecisionInput, CreateWorkInput, ReplaceSeatTodoPlanInput,
    Store,
};
use std::{fs, path::PathBuf, process::ExitCode};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureFixture {
    Standard,
    HullChat,
    ProjectHome,
    BusySeatSend,
    Sidebar,
    RevokedLead,
    AskUserResult,
    SavedSummary,
    Away,
}

const SEATS: &[(&str, &str, Option<&str>)] = &[
    (
        "Builder",
        "implementer",
        Some("Resume the interrupted project task"),
    ),
    ("Reviewer", "reviewer", Some("Review the project home PR")),
    ("Designer", "designer", Some("Grade the release build")),
    ("Researcher", "researcher", None),
];

const TRANSCRIPT: &[(Role, &str)] = &[
    (
        Role::User,
        "Resume the interrupted project task after reviewing its current state.",
    ),
    (
        Role::Assistant,
        "Reviewing the task recovery contract and current workspace state first.",
    ),
    (
        Role::Assistant,
        "The adapter now reports no session, live output, ended output and retention gaps as distinct states.",
    ),
    (Role::User, "Good. Add a test for the retention gap."),
];

const BUSY_SEAT_SEND_MESSAGE: &str = "After this run finishes, review the current retry behavior.";

/// Questions waiting on the user: (asking seat, question, options).
const QUESTIONS: &[(&str, &str, &[&str])] = &[
    (
        "Reviewer",
        "Should we merge now or wait for cost data?",
        &["Merge with cost hidden", "Wait for cost data"],
    ),
    (
        "Designer",
        "Use the Zed or the Linear pattern for the sidebar project switcher?",
        &["Zed", "Linear"],
    ),
    (
        "Reviewer",
        "Where should project notes live?",
        &["Keep it visible", "Hide it"],
    ),
    (
        "Designer",
        "When should we publish the summary?",
        &["Keep it visible", "Hide it"],
    ),
    (
        "Reviewer",
        "Which direction should the project summary take?",
        &["Keep the current summary", "Rewrite the summary"],
    ),
    (
        "Designer",
        "How should we frame the release?",
        &["Use the suggested copy", "Keep the existing copy"],
    ),
    (
        "Reviewer",
        "Which rollout should we use?",
        &["Reject this suggestion", "Keep it available"],
    ),
    (
        "Designer",
        "How should we handle this open decision?",
        &["Answer it manually", "Wait for more evidence"],
    ),
    (
        "Reviewer",
        "How should we balance a reversible rollout with missing cost data?",
        &[
            "Keep the established direction while making the rollout reversible",
            "Pause the rollout until every open question is resolved",
        ],
    ),
    (
        "Reviewer",
        "Which support channel should launch first?",
        &["Email", "Chat"],
    ),
    (
        "Designer",
        "When should we review the new navigation?",
        &["After launch", "Before launch"],
    ),
];

fn main() -> ExitCode {
    let Ok((fixture, root)) = parse_args(std::env::args_os().skip(1)) else {
        print_usage();
        return ExitCode::from(2);
    };
    if let Err(error) = root_preflight::validate(&root) {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    match runtime.block_on(seed(&root, fixture)) {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("capture_seed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(CaptureFixture, PathBuf), ()> {
    let first = args.next().ok_or(())?;
    let (fixture, root) = match first.to_str() {
        Some("--project-home-fixture") => (
            CaptureFixture::ProjectHome,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--hull-chat-fixture") => (
            CaptureFixture::HullChat,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--sidebar-fixture") => (
            CaptureFixture::Sidebar,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--busy-seat-send-fixture") => (
            CaptureFixture::BusySeatSend,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--revoked-lead-fixture") => (
            CaptureFixture::RevokedLead,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--ask-user-result-fixture") => (
            CaptureFixture::AskUserResult,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--saved-summary-fixture") => (
            CaptureFixture::SavedSummary,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--away-fixture") => (
            CaptureFixture::Away,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some(value) if value.starts_with('-') => return Err(()),
        Some(_) | None => (CaptureFixture::Standard, PathBuf::from(first)),
    };
    if args.next().is_some() {
        return Err(());
    }
    Ok((fixture, root))
}

fn print_usage() {
    eprintln!(
        "usage: capture_seed [--hull-chat-fixture|--project-home-fixture|--busy-seat-send-fixture|--sidebar-fixture|--revoked-lead-fixture|--ask-user-result-fixture|--saved-summary-fixture|--away-fixture] <empty-scratch-dir>"
    );
}

#[allow(clippy::too_many_lines)] // Keep one fixture's setup, population, and teardown in lifecycle order.
async fn seed(
    root: &std::path::Path,
    fixture: CaptureFixture,
) -> Result<String, Box<dyn std::error::Error>> {
    let sidebar_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar | CaptureFixture::ProjectHome | CaptureFixture::RevokedLead
    );
    let todo_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar | CaptureFixture::RevokedLead
    );
    fs::create_dir_all(root)?;
    if fixture == CaptureFixture::HullChat {
        let store = Store::open(root.join("hull.sqlite"))?;
        seed_hull_chat_transcript(&store)?;
        return Ok(format!(
            "seeded {} with project-free Hull chat transcript",
            root.display()
        ));
    }
    let project = ProjectId::new();
    fs::write(root.join("project-id"), project.as_uuid().to_string())?;
    let store = Store::open(root.join("hull.sqlite"))?;
    let artifacts = root.join("artifacts");
    let runtime = Runtime::new(store.clone(), artifacts.clone(), vec![], vec![])?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: if fixture == CaptureFixture::ProjectHome {
                "Capture project".into()
            } else {
                "Hull".into()
            },
            root: root.to_path_buf(),
        })
        .await?;

    let (seat_ids, transcript_seat) = create_capture_seats(&runtime, &store, project).await?;
    let away_interval = if fixture == CaptureFixture::Away {
        Some(set_presence(&store, PresenceMode::Away, None)?)
    } else {
        None
    };

    let project_home_scope = if sidebar_fixture {
        Some(seed_sidebar_fixture(&store, project, &seat_ids)?)
    } else {
        None
    };
    let (seat, task) = transcript_seat.ok_or("no seat with a task")?;
    seed_transcript(&store, project, seat, task, fixture)?;
    let questions = if todo_fixture {
        Vec::new()
    } else {
        seed_questions(&store, project, &seat_ids)?
    };
    if fixture == CaptureFixture::ProjectHome {
        let designer = seat_ids
            .iter()
            .find_map(|(name, seat)| (*name == "Designer").then_some(*seat))
            .ok_or("project-home fixture is missing Designer")?;
        let failed_task = TaskId::new();
        let scope =
            project_home_scope.ok_or("project-home fixture is missing its mission scope")?;
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("review/checklist.md")?,
            ContentHash::sha256(b"capture seed failed review checklist"),
        );
        store.create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task: failed_task,
            scope,
            title: "Resolve the failed review check".to_owned(),
            outcome: "Confirm the review checklist is complete".to_owned(),
            done_condition: "The checklist has a passing review result".to_owned(),
            first_obligation: QueueItemId::new(),
            owner: designer,
            source_revision: Some(source_revision.clone()),
        })?;
        seed_failed_project_run(&store, designer, failed_task, scope)?;
    }
    if matches!(fixture, CaptureFixture::RevokedLead) {
        seed_revoked_lead_fixture(&runtime, project).await?;
    }
    if let Some(interval) = away_interval {
        set_presence(&store, PresenceMode::Present, Some(interval))?;
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    let summary = format_seed_summary(root, project, fixture, questions.len());
    Ok(summary)
}

fn seed_hull_chat_transcript(store: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let run = RunId::new();
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Host,
        seat: SeatId::HULL_LEAD,
        route_id: "capture-seed".to_owned(),
        model: "capture-seed".to_owned(),
    })?;
    let messages = [
        (
            Role::User,
            "Help me plan a safe release checklist for the new command-line importer. I want a concise summary first, then concrete verification steps.",
        ),
        (
            Role::Assistant,
            "## Release plan\n\nTreat the importer as a boundary: validate inputs before writing, stage output before replacing files, and make recovery explicit. The checklist below keeps the first rollout reversible.",
        ),
        (
            Role::User,
            "Show the core validation flow as Rust code, including how to report an invalid path without panicking.",
        ),
        (
            Role::Assistant,
            "```rust\nfn validate_input(path: &Path) -> Result<(), ImportError> {\n    if !path.is_file() {\n        return Err(ImportError::InputNotFound(path.to_path_buf()));\n    }\n    Ok(())\n}\n```\n\nReturn a typed error to the caller and leave the destination untouched until validation succeeds.",
        ),
        (
            Role::User,
            "I also need something useful to find later. Please explain the recovery and verification plan in detail, with searchable terms like dry run, checksum, atomic rename, rollback, and partial failure.",
        ),
        (
            Role::Assistant,
            "### Verification and recovery\n\nStart with a **dry run** that parses every source record and reports the destination paths without writing. For each staged output, calculate a checksum and compare the staged bytes with the expected content before installation. Keep the original destination available until the new file is ready, then use an atomic rename so readers see either the old file or the complete replacement.\n\nIf validation fails, stop before creating output. If a checksum differs, report the affected input and preserve the staged file for diagnosis. If installation encounters a partial failure, restore the prior file from the staging backup and report whether rollback completed. Never label a partial import successful.\n\nFor the first release, test empty input, malformed records, duplicate paths, permission errors, checksum mismatch, interrupted writes, and rollback failure. Record the exact source and destination in the final summary so a future Find search for `atomic rename` or `partial failure` lands on this decision.",
        ),
    ];
    for (role, text) in messages {
        let message = Message::new(
            MessageId::new(),
            role,
            vec![ContentBlock::Text { text: text.into() }],
        );
        store.append_transcript(run, AttemptId::FIRST, message)?;
    }
    store.finish_run(
        CommandId::new(),
        run,
        RunState::Completed,
        SeatId::HULL_LEAD,
        None,
    )?;
    Ok(())
}

/// Starts or ends the app-wide Away interval as the user, so the questions and transcript seeded
/// in between show up in the returned "While you were away" briefing.
fn set_presence(
    store: &Store,
    mode: PresenceMode,
    interval: Option<AwayIntervalId>,
) -> Result<AwayIntervalId, Box<dyn std::error::Error>> {
    let interval = interval.unwrap_or_else(AwayIntervalId::new);
    store.set_presence(SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: store.away_policy()?.revision,
        mode,
        interval: Some(interval),
    })?;
    Ok(interval)
}

fn format_seed_summary(
    root: &std::path::Path,
    project: ProjectId,
    fixture: CaptureFixture,
    question_count: usize,
) -> String {
    format!(
        "seeded {} with project {project}, {} seats, {} transcript messages, {} open questions{}",
        root.display(),
        SEATS.len(),
        TRANSCRIPT.len()
            + usize::from(matches!(fixture, CaptureFixture::BusySeatSend))
            + usize::from(matches!(
                fixture,
                CaptureFixture::AskUserResult | CaptureFixture::SavedSummary
            ))
            + usize::from(fixture == CaptureFixture::Standard),
        question_count,
        if matches!(fixture, CaptureFixture::ProjectHome) {
            ", synthetic Project Home capture data"
        } else if matches!(fixture, CaptureFixture::AskUserResult) {
            ", simulated ask_user result"
        } else if matches!(fixture, CaptureFixture::SavedSummary) {
            ", simulated saved compaction summary"
        } else if matches!(fixture, CaptureFixture::BusySeatSend) {
            ", simulated post-send message to a busy seat"
        } else if matches!(fixture, CaptureFixture::Away) {
            ", returned from an away interval"
        } else {
            ""
        }
    )
}

async fn seed_revoked_lead_fixture(
    runtime: &Runtime,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let designation = runtime.project_lead_designation(project).await?;
    let designation = if designation.state == ProjectLeadState::Uninitialized {
        runtime
            .ensure_default_project_lead(project)
            .await?
            .designation
    } else {
        designation
    };
    let seat = designation
        .seat
        .filter(|_| designation.state == ProjectLeadState::Designated)
        .ok_or("revoked-lead fixture needs an active default lead")?;
    runtime.revoke_project_lead(project, seat).await?;
    Ok(())
}

async fn create_capture_seats(
    runtime: &Runtime,
    store: &Store,
    project: ProjectId,
) -> Result<(Vec<(&'static str, SeatId)>, Option<(SeatId, TaskId)>), Box<dyn std::error::Error>> {
    let mut transcript_seat = None;
    let mut seat_ids = Vec::new();
    for (name, role, task_title) in SEATS {
        let seat = SeatId::new();
        seat_ids.push((*name, seat));
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: (*name).into(),
                role: (*role).into(),
            })
            .await?;
        if let Some(title) = task_title {
            let task = TaskId::new();
            store.create_task(
                CommandId::new(),
                project,
                task,
                title,
                QueueItemId::new(),
                seat,
            )?;
            transcript_seat.get_or_insert((seat, task));
        }
    }
    Ok((seat_ids, transcript_seat))
}

fn seed_sidebar_fixture(
    store: &Store,
    project: ProjectId,
    seats: &[(&str, SeatId)],
) -> Result<Scope, Box<dyn std::error::Error>> {
    let pods = [(PodId::new(), "Build team"), (PodId::new(), "Review team")];
    for (pod, name) in pods {
        store.create_pod(CreatePodInput {
            command_id: CommandId::new(),
            project,
            pod,
            name: name.into(),
            actor: Actor::User,
        })?;
    }
    for (name, pod) in [
        ("Builder", Some(pods[0].0)),
        ("Reviewer", Some(pods[1].0)),
        ("Designer", Some(pods[1].0)),
    ] {
        let seat = seats
            .iter()
            .find_map(|(seat_name, seat)| (*seat_name == name).then_some(*seat))
            .ok_or_else(|| format!("sidebar fixture is missing {name}"))?;
        store.set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
            project,
            seat,
            pod,
            actor: Actor::User,
        })?;
    }

    let mission = MissionId::new();
    store.create_mission(CreateMissionInput {
        command_id: CommandId::new(),
        project,
        mission,
        name: "Hull v1 sidebar".into(),
        goal: None,
        done_condition: None,
    })?;
    let mut project_home_scope = None;
    for name in ["Project tree", "Needs You and seats"] {
        let slice = SliceId::new();
        store.create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None)?,
            slice,
            name: name.into(),
        })?;
        if name == "Project tree" {
            project_home_scope = Some(Scope::new(project, Some(mission), Some(slice))?);
        }
    }
    let second_mission = MissionId::new();
    store.create_mission(CreateMissionInput {
        command_id: CommandId::new(),
        project,
        mission: second_mission,
        name: "User model".into(),
        goal: None,
        done_condition: None,
    })?;
    store.create_slice(CreateSliceInput {
        command_id: CommandId::new(),
        parent: Scope::new(project, Some(second_mission), None)?,
        slice: SliceId::new(),
        name: "Review evidence".into(),
    })?;
    project_home_scope.ok_or_else(|| "project-home mission slice was not created".into())
}

fn seed_failed_project_run(
    store: &Store,
    seat: SeatId,
    task: TaskId,
    scope: Scope,
) -> Result<(), Box<dyn std::error::Error>> {
    let run = RunId::new();
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project {
            project: scope.project(),
            task,
        },
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    })?;
    store.finish_run(CommandId::new(), run, RunState::Failed, seat, None)?;
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "The capture seed creates one coherent transcript fixture through the public Store API."
)]
fn seed_transcript(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    fixture: CaptureFixture,
) -> Result<(), Box<dyn std::error::Error>> {
    let run = RunId::new();
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project {
            project: Scope::new(project, None, None)?.project(),
            task,
        },
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    })?;
    let attempt = AttemptId::FIRST;
    let commit_message = |message: Message| -> Result<(), Box<dyn std::error::Error>> {
        store.append_transcript(run, attempt, message)?;
        Ok(())
    };
    let mut last_message = None;
    let transcript = TRANSCRIPT.iter().copied().chain(
        matches!(fixture, CaptureFixture::BusySeatSend)
            .then_some((Role::User, BUSY_SEAT_SEND_MESSAGE)),
    );
    for (role, text) in transcript {
        let id = MessageId::new();
        let message = Message::new(id, role, vec![ContentBlock::Text { text: text.into() }]);
        commit_message(message)?;
        last_message = Some(id);
    }
    if matches!(fixture, CaptureFixture::SavedSummary) {
        let covered = last_message.ok_or("summary requires a preceding message")?;
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "## Objective\nResume the interrupted project task.\n\n## Decisions\nKeep no session, live output, ended output and retention gaps distinct.\n\n## Next\nAdd a test for the retention gap.".into(),
            }],
        )
        .with_covered_up_to(covered);
        commit_message(message)?;
    }
    if matches!(fixture, CaptureFixture::AskUserResult) {
        let response = serde_json::to_string(&serde_json::json!({
            "decision_id": DecisionId::new().as_uuid(),
            "outcome": "recorded"
        }))?;
        let message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                ToolCallId::new(),
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text: response }],
                },
            ))],
        );
        commit_message(message)?;
    }
    if matches!(fixture, CaptureFixture::Standard) {
        let message = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "Hook diagnostic from project hooks.json: hook process output was not valid JSON"
                    .into(),
            }],
        );
        commit_message(message)?;
    }
    let items = capture_seed_todo_items();
    store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
        command_id: CommandId::new(),
        project,
        seat,
        run,
        actor: Actor::Seat(seat),
        owner: seat,
        expected_revision: 0,
        content: TodoPlanContent { items },
    })?;
    Ok(())
}

fn capture_seed_todo_items() -> Vec<TodoItem> {
    vec![
        TodoItem {
            id: TodoItemId::new(),
            title: "Review the interrupted task".into(),
            status: TodoStatus::Completed,
            blocked_reason: None,
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "Resume work after seat recovery".into(),
            status: TodoStatus::InProgress,
            blocked_reason: Some("Waiting for the seat to become available".into()),
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "Reconcile workspace changes".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "Confirm generated files are intact".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        },
    ]
}

/// Builds a visibly labelled capture dataset using the same Runtime generation and Store
/// admission paths as an ordinary suggestion. The provider is an in-process deterministic fake.
/// Opens every entry in `QUESTIONS` from its seeded seat.
fn seed_questions(
    store: &Store,
    project: ProjectId,
    seat_ids: &[(&str, SeatId)],
) -> Result<Vec<(DecisionRequest, SeatId)>, Box<dyn std::error::Error>> {
    let mut requests = Vec::new();
    for (asker, question, options) in QUESTIONS {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (name == asker).then_some(*id))
            .ok_or("question asker is not a seeded seat")?;
        requests.push((
            seed_question(store, project, seat, question, options)?,
            seat,
        ));
    }
    Ok(requests)
}

/// Opens one question from `seat` and routes it to the user, as a seat asking would.
fn seed_question(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    question: &str,
    options: &[&str],
) -> Result<DecisionRequest, Box<dyn std::error::Error>> {
    let created_at = Timestamp::from_utc(chrono::Utc::now());
    let request = DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None)?,
        created_at,
        origin: DecisionOrigin {
            task: None,
            obligation: None,
            requester: seat,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: created_at,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: created_at,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: question.into(),
        response_options: options
            .iter()
            .map(|label| DecisionOption {
                id: DecisionOptionId::new(),
                response: DecisionResponseKind::Choose,
                label: (*label).into(),
                constraints: Vec::new(),
            })
            .collect(),
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    let decision = request.id;
    store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(seat),
        owner: seat,
        request: request.clone(),
    })?;
    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(seat),
        owner: Some(seat),
        user_override_reason: None,
    })?;
    Ok(request)
}
