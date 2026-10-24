//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. It writes one project, several seats with task titles, and one
//! seat whose task has a committed transcript. Nothing is faked in the app: every row comes from
//! the Store through the Runtime, the same path a real workspace uses.

use hull_core::{
    ArtifactRef, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunContext, RunId, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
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
    for (name, role, task_title) in SEATS {
        let seat = SeatId::new();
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
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(format!(
        "seeded {} with project {project}, {} seats, {} transcript messages",
        root.display(),
        SEATS.len(),
        TRANSCRIPT.len()
    ))
}
