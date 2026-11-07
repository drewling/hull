//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. The Project Home mode writes a synthetic named project with seats,
//! active work and open questions. Its loading/error capture states are injected only by the
//! offscreen-capture app and are not Runtime-backed failures.

#[path = "capture_seed/root_preflight.rs"]
mod root_preflight;

use hull_core::{
    Actor, ArtifactRef, AwayIntervalId, BlockedWorkContext, CommandId, ContentBlock, ContentHash,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, Message, MessageId, MissionId, PodId,
    PresenceMode, ProjectId, ProjectRelativePath, QueueItemId, ReviewLink, Role, RunContext, RunId,
    RunState, Scope, SeatId, SetPresenceInput, SliceId, SourceRevision, TaskId, Timestamp,
    TodoItem, TodoItemId, TodoPlanContent, TodoStatus, ToolCallId, ToolOutcome, ToolResult,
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
    ProjectHome,
    BusySeatSend,
    Sidebar,
    RootlessProject,
    RevokedLead,
    ReviewLinks,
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
        Some("--sidebar-fixture") => (
            CaptureFixture::Sidebar,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--busy-seat-send-fixture") => (
            CaptureFixture::BusySeatSend,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--rootless-project-fixture") => (
            CaptureFixture::RootlessProject,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--revoked-lead-fixture") => (
            CaptureFixture::RevokedLead,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--review-links-fixture") => (
            CaptureFixture::ReviewLinks,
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
        "usage: capture_seed [--project-home-fixture|--busy-seat-send-fixture|--sidebar-fixture|--rootless-project-fixture|--revoked-lead-fixture|--review-links-fixture|--ask-user-result-fixture|--saved-summary-fixture|--away-fixture] <empty-scratch-dir>"
    );
}

#[allow(clippy::too_many_lines)] // Keep one fixture's setup, population, and teardown in lifecycle order.
async fn seed(
    root: &std::path::Path,
    fixture: CaptureFixture,
) -> Result<String, Box<dyn std::error::Error>> {
    let sidebar_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar
            | CaptureFixture::ProjectHome
            | CaptureFixture::RootlessProject
            | CaptureFixture::RevokedLead
    );
    let review_links_fixture = matches!(fixture, CaptureFixture::ReviewLinks);
    let todo_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar | CaptureFixture::RootlessProject | CaptureFixture::RevokedLead
    );
    fs::create_dir_all(root)?;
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
            root: if fixture == CaptureFixture::RootlessProject {
                None
            } else {
                Some(root.to_path_buf())
            },
        })
        .await?;

    let (seat_ids, transcript_seat) = create_capture_seats(&runtime, &store, project).await?;
    let away_interval = if fixture == CaptureFixture::Away {
        Some(set_presence(&store, PresenceMode::Away, None)?)
    } else {
        None
    };

    let project_home_scope = if sidebar_fixture {
        Some(seed_sidebar_fixture(&runtime, &store, project, &seat_ids).await?)
    } else {
        None
    };
    if !review_links_fixture {
        let (seat, task) = transcript_seat.ok_or("no seat with a task")?;
        seed_transcript(&store, &artifacts, project, seat, task, fixture)?;
    }
    let questions = if todo_fixture {
        Vec::new()
    } else if review_links_fixture {
        seed_review_links_question(&store, root, &artifacts, project, &seat_ids)?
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
        seed_failed_project_run(&store, designer, failed_task, scope, source_revision)?;
    }
    if matches!(fixture, CaptureFixture::RevokedLead) {
        seed_revoked_lead_fixture(&runtime, project).await?;
    }
    if let Some(interval) = away_interval {
        set_presence(&store, PresenceMode::Present, Some(interval))?;
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    let summary = format_seed_summary(root, project, fixture, questions.len());
    if review_links_fixture {
        let decision = questions
            .first()
            .map(|(request, _)| request.id)
            .ok_or("review-link fixture did not create a decision")?;
        Ok(format!("{summary}; review decision {decision}"))
    } else {
        Ok(summary)
    }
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
        } else if matches!(fixture, CaptureFixture::ReviewLinks) {
            " with typed review links"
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

async fn seed_sidebar_fixture(
    runtime: &Runtime,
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
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "Hull v1 sidebar".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await?;
    let mut project_home_scope = None;
    for name in ["Project tree", "Needs You and seats"] {
        let slice = SliceId::new();
        runtime
            .submit(RuntimeCommand::CreateSlice {
                input: CreateSliceInput {
                    command_id: CommandId::new(),
                    parent: Scope::new(project, Some(mission), None)?,
                    slice,
                    name: name.into(),
                },
            })
            .await?;
        if name == "Project tree" {
            project_home_scope = Some(Scope::new(project, Some(mission), Some(slice))?);
        }
    }
    let second_mission = MissionId::new();
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission: second_mission,
                name: "User model".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await?;
    runtime
        .submit(RuntimeCommand::CreateSlice {
            input: CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(second_mission), None)?,
                slice: SliceId::new(),
                name: "Review evidence".into(),
            },
        })
        .await?;
    project_home_scope.ok_or_else(|| "project-home mission slice was not created".into())
}

fn seed_failed_project_run(
    store: &Store,
    seat: SeatId,
    task: TaskId,
    scope: Scope,
    source_revision: SourceRevision,
) -> Result<(), Box<dyn std::error::Error>> {
    let fence = store
        .acquire_owner(
            scope.project(),
            seat,
            "capture-seed-failed-run",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )?
        .fence;
    let run = RunId::new();
    store.begin_run(
        CommandId::new(),
        RunContext::new(run, task, scope, fence, vec![source_revision]),
    )?;
    store.transition_run(CommandId::new(), run, RunState::Failed, fence)?;
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "The capture seed creates one coherent transcript fixture through the public Store API."
)]
fn seed_transcript(
    store: &Store,
    artifacts: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    fixture: CaptureFixture,
) -> Result<(), Box<dyn std::error::Error>> {
    let fence = store
        .acquire_owner(
            project,
            seat,
            "capture-seed",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )?
        .fence;
    let run = RunId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md")?,
        ContentHash::sha256(b"capture seed instructions"),
    );
    store.begin_run(
        CommandId::new(),
        RunContext::new(
            run,
            task,
            Scope::new(project, None, None)?,
            fence,
            vec![source_revision.clone()],
        ),
    )?;
    let commit_message = |sequence, message: Message| -> Result<(), Box<dyn std::error::Error>> {
        let bytes = serde_json::to_vec(&message)?;
        let path = ProjectRelativePath::new(format!("transcript/{sequence}.json"))?;
        let full_path = artifacts.join(path.as_str());
        fs::create_dir_all(full_path.parent().ok_or("artifact path has no parent")?)?;
        fs::write(&full_path, &bytes)?;
        store.commit_transcript(
            CommandId::new(),
            run,
            ArtifactRef {
                path,
                content_hash: ContentHash::sha256(&bytes),
                media_type: Some("application/json".into()),
            },
            sequence,
            fence,
        )?;
        Ok(())
    };
    let mut last_message = None;
    let transcript = TRANSCRIPT.iter().copied().chain(
        matches!(fixture, CaptureFixture::BusySeatSend)
            .then_some((Role::User, BUSY_SEAT_SEND_MESSAGE)),
    );
    for (sequence, (role, text)) in (0_u64..).zip(transcript) {
        let id = MessageId::new();
        let message = Message::new(id, role, vec![ContentBlock::Text { text: text.into() }]);
        commit_message(sequence, message)?;
        last_message = Some(id);
    }
    let mut next_sequence = u64::try_from(TRANSCRIPT.len())?;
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
        commit_message(next_sequence, message)?;
        next_sequence += 1;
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
                None,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text: response }],
                },
            ))],
        );
        commit_message(next_sequence, message)?;
        next_sequence += 1;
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
        commit_message(next_sequence, message)?;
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
            seed_question(
                store,
                project,
                seat,
                QuestionFixture {
                    asker,
                    question,
                    options,
                    evidence: &[],
                    review_links: &[],
                },
            )?,
            seat,
        ));
    }
    Ok(requests)
}

#[derive(Clone, Copy)]
struct QuestionFixture<'a> {
    asker: &'a str,
    question: &'a str,
    options: &'a [&'a str],
    evidence: &'a [ArtifactRef],
    review_links: &'a [ReviewLink],
}

fn seed_review_links_question(
    store: &Store,
    project_root: &std::path::Path,
    artifact_root: &std::path::Path,
    project: ProjectId,
    seat_ids: &[(&str, SeatId)],
) -> Result<Vec<(DecisionRequest, SeatId)>, Box<dyn std::error::Error>> {
    let seat = seat_ids
        .iter()
        .find_map(|(name, id)| (*name == "Reviewer").then_some(*id))
        .ok_or("review-link fixture needs a Reviewer seat")?;

    let project_file_path = ProjectRelativePath::new("docs/review-notes.md")?;
    let project_file_bytes = b"Capture-only project review notes.\n";
    fs::create_dir_all(project_root.join("docs"))?;
    fs::write(
        project_root.join(project_file_path.as_str()),
        project_file_bytes,
    )?;

    let artifact_bytes = b"Capture-only review artifact.\n";
    let artifact_path = ProjectRelativePath::new(format!("{project}/review-links.md"))?;
    let artifact = ArtifactRef {
        path: artifact_path.clone(),
        content_hash: ContentHash::sha256(artifact_bytes),
        media_type: Some("text/markdown".into()),
    };
    let artifact_file = artifact_root.join(artifact_path.as_str());
    if let Some(parent) = artifact_file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&artifact_file, artifact_bytes)?;

    let evidence = [artifact.clone()];
    let review_links = [
        ReviewLink::Url {
            label: "Example website".into(),
            target: "https://example.com/review-link-fixture".into(),
        },
        ReviewLink::ProjectFile {
            label: "Project review notes".into(),
            target: project_file_path,
        },
        ReviewLink::Artifact {
            label: "Review artifact".into(),
            target: artifact,
        },
    ];
    let request = seed_question(
        store,
        project,
        seat,
        QuestionFixture {
            asker: "Reviewer",
            question: "Review these links before choosing a rollout.",
            options: &["Proceed", "Wait"],
            evidence: &evidence,
            review_links: &review_links,
        },
    )?;
    Ok(vec![(request, seat)])
}

/// Opens one question from `seat` and routes it to the user, as a seat asking would.
fn seed_question(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    fixture: QuestionFixture<'_>,
) -> Result<DecisionRequest, Box<dyn std::error::Error>> {
    let QuestionFixture {
        asker,
        question,
        options,
        evidence,
        review_links,
    } = fixture;
    let holder = format!("capture-seed-{asker}");
    let fence = store
        .acquire_owner(
            project,
            seat,
            &holder,
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )?
        .fence;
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
            requester_generation: fence.generation,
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
            count: 0,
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
                action: None,
            })
            .collect(),
        evidence: evidence.to_vec(),
        proposal: None,
        review_links: review_links.to_vec(),
    };
    let decision = request.id;
    store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(seat),
        fence,
        request: request.clone(),
    })?;
    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(seat),
        fence: Some(fence),
        user_override_reason: None,
    })?;
    store.release_owner(project, fence, &holder)?;
    Ok(request)
}
