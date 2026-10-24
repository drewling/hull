//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. It writes one project, several seats with task titles, and one
//! seat whose task has a committed transcript. Nothing is faked in the app: every row comes from
//! the Store through the Runtime, the same path a real workspace uses.

use hull_core::{
    Actor, ArtifactRef, BlockedWorkContext, CommandId, ContentBlock, ContentHash, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionRevision, DecisionRouteHop, DecisionState,
    DecisionUrgency, Message, MessageId, ProjectId, ProjectRelativePath, QueueItemId, Role,
    RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::{AdvanceDecisionRouteInput, CreateDecisionInput, Store};
use std::{fs, path::PathBuf, process::ExitCode};

const SEATS: &[(&str, &str, Option<&str>)] = &[
    (
        "Builder",
        "implementer",
        Some("Wire the terminal tab to the PTY"),
    ),
    ("Reviewer", "reviewer", Some("Review the project home PR")),
    ("Designer", "designer", Some("Grade the release build")),
    ("Researcher", "researcher", None),
];

const TRANSCRIPT: &[(Role, &str)] = &[
    (
        Role::User,
        "Wire the terminal tab to the PTY and keep input read-only until control is acquired.",
    ),
    (
        Role::Assistant,
        "Reading crates/app/src/terminal.rs and the runtime terminal facade first.",
    ),
    (
        Role::Assistant,
        "The adapter now reports no session, live output, ended output and retention gaps as distinct states.",
    ),
    (Role::User, "Good. Add a test for the retention gap."),
];

/// Questions waiting on the user: (asking seat, question, options).
const QUESTIONS: &[(&str, &str, &[&str])] = &[
    (
        "Reviewer",
        "Merge the project home PR with the cost line hidden, or wait for cost data?",
        &["Merge with cost hidden", "Wait for cost data"],
    ),
    (
        "Designer",
        "Use the Zed or the Linear pattern for the sidebar project switcher?",
        &["Zed", "Linear"],
    ),
];

fn main() -> ExitCode {
    let Some(root) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: capture_seed <empty-scratch-dir>");
        return ExitCode::from(2);
    };
    if fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_some()) {
        eprintln!("capture_seed: {} is not empty", root.display());
        return ExitCode::from(2);
    }
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    match runtime.block_on(seed(&root)) {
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

async fn seed(root: &std::path::Path) -> Result<String, Box<dyn std::error::Error>> {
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
            name: "Hull".into(),
            root: Some(root.to_path_buf()),
        })
        .await?;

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
            if transcript_seat.is_none() {
                transcript_seat = Some((seat, task));
            }
        }
    }

    let (seat, task) = transcript_seat.ok_or("no seat with a task")?;
    let fence = store
        .acquire_owner(
            seat,
            "capture-seed",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )?
        .fence;
    let run = RunId::new();
    store.begin_run(
        CommandId::new(),
        RunContext::new(
            run,
            task,
            Scope::new(project, None, None)?,
            fence,
            vec![SourceRevision::new(
                ProjectRelativePath::new("instructions.md")?,
                ContentHash::sha256(b"capture seed instructions"),
            )],
        ),
    )?;
    for (sequence, (role, text)) in (0_u64..).zip(TRANSCRIPT) {
        let message = Message::new(
            MessageId::new(),
            *role,
            vec![ContentBlock::Text {
                text: (*text).into(),
            }],
        );
        let bytes = serde_json::to_vec(&message)?;
        let path = ProjectRelativePath::new(format!("transcript/{sequence}.json"))?;
        let full_path = artifacts.join(path.as_str());
        fs::create_dir_all(full_path.parent().ok_or("artifact path has no parent")?)?;
        fs::write(&full_path, &bytes)?;
        let artifact = ArtifactRef {
            path,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".into()),
        };
        store.commit_transcript(CommandId::new(), run, artifact, sequence, fence)?;
    }
    seed_questions(&store, project, &seat_ids)?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(format!(
        "seeded {} with project {project}, {} seats, {} transcript messages, {} open questions",
        root.display(),
        SEATS.len(),
        TRANSCRIPT.len(),
        QUESTIONS.len()
    ))
}

/// Opens every entry in `QUESTIONS` from its seeded seat.
fn seed_questions(
    store: &Store,
    project: ProjectId,
    seat_ids: &[(&str, SeatId)],
) -> Result<(), Box<dyn std::error::Error>> {
    for (asker, question, options) in QUESTIONS {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (name == asker).then_some(*id))
            .ok_or("question asker is not a seeded seat")?;
        seed_question(store, project, seat, asker, question, options)?;
    }
    Ok(())
}

/// Opens one question from `seat` and routes it to the user, as a seat asking would.
fn seed_question(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    asker: &str,
    question: &str,
    options: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    let holder = format!("capture-seed-{asker}");
    let fence = store
        .acquire_owner(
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
        evidence: Vec::new(),
        proposal: None,
    };
    let decision = request.id;
    store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(seat),
        fence,
        request,
    })?;
    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(seat),
        fence: Some(fence),
        user_override_reason: None,
    })?;
    store.release_owner(fence, &holder)?;
    Ok(())
}
