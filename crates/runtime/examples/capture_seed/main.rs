//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. The Project Home mode writes a synthetic named project with seats,
//! active work and open questions. Its loading/error capture states are injected only by the
//! offscreen-capture app and are not Runtime-backed failures.

mod root_preflight;
mod routine;

use hull_core::CreateWorkInput;
use hull_core::{
    Actor, AttemptId, AwayIntervalId, BlockedWorkContext, ContentBlock, CreateMissionInput,
    CreateSliceInput, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision, DecisionState,
    DecisionUrgency, Message, MessageId, MissionId, PodId, PresenceMode, ProjectId, Role, RunId,
    RunState, Scope, SeatId, SetPresenceInput, SliceId, TaskId, Timestamp, TodoItem, TodoItemId,
    TodoPlanContent, TodoStatus, ToolCall, ToolCallId, ToolOutcome, ToolResult,
};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::{CreateDecisionInput, ReplaceSeatTodoPlanInput, Store};
use std::{fs, path::PathBuf, process::ExitCode};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureFixture {
    Standard,
    OlderRuns,
    LongRun,
    EmptyHull,
    CodeBlock,
    LargeCodeBlock,
    MarkdownQuote,
    ToolRows,
    SkillActivity,
    FailedImageEdit,
    QueuedMessage,
    InboxHandling,
    InboxAnswered,
    UnavailableModel,
    ProjectHome,
    ProjectHomeSiteReference,
    CompletedResults,
    CompletedResultMarkdown,
    RoutinePageFailure,
    RoutineResult,
    RoutineRestart,
    SkillFolders,
    BusySeatSend,
    Sidebar,
    AskUserResult,
    SavedSummary,
    Delegation,
    HostDelegation,
    Away,
    AwaySiteReference,
    AwayLong,
    AwayEmpty,
    InboxSiteReference,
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

const MARKDOWN_QUOTE_MESSAGE: &str = "> The original files stay in the project folder.";
const BUSY_SEAT_SEND_MESSAGE: &str = "After this run finishes, review the current retry behavior.";

const RELAYED_REPLY: &str = "Message from Reviewer on Hull:\n\nThe release notes are ready.\n\n**Changed:**\n- Tightened the intro\n- Fixed the links in `docs/notes.md`";
const DELEGATION_REQUEST: &str = "Check the release notes for the alpha build and report any gaps.";

const CODE_BLOCK_MESSAGE: &str = r#"```
plain sample line one
plain sample line two
plain sample line three
plain sample line four
plain sample line five
plain sample line six
```

```text
plain text sample line one
plain text sample line two
plain text sample line three
plain text sample line four
plain text sample line five
plain text sample line six
```

```json
{
  "status": "ready",
  "items": [
    "first",
    "second",
    "third"
  ],
  "enabled": true
}
```

```rust
fn main() {
    let status = "ready";
    let count = 3;
    for item in 0..count {
        println!("{status}: {item}");
    }
}
```

```bash
#!/usr/bin/env bash
set -euo pipefail
status="ready"
count=3
for item in 1 2 3; do
  printf '%s: %s\n' "$status" "$item"
done
```"#;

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
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("capture_seed: could not start runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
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

const FIXTURE_FLAGS: &[(&str, CaptureFixture)] = &[
    ("--older-runs-fixture", CaptureFixture::OlderRuns),
    ("--long-run-fixture", CaptureFixture::LongRun),
    ("--empty-hull-fixture", CaptureFixture::EmptyHull),
    ("--code-block-fixture", CaptureFixture::CodeBlock),
    ("--large-code-block-fixture", CaptureFixture::LargeCodeBlock),
    ("--markdown-quote-fixture", CaptureFixture::MarkdownQuote),
    ("--tool-row-fixture", CaptureFixture::ToolRows),
    ("--skill-activity-fixture", CaptureFixture::SkillActivity),
    (
        "--failed-image-edit-fixture",
        CaptureFixture::FailedImageEdit,
    ),
    ("--queued-message-fixture", CaptureFixture::QueuedMessage),
    ("--inbox-handling-fixture", CaptureFixture::InboxHandling),
    (
        "--inbox-site-reference-fixture",
        CaptureFixture::InboxSiteReference,
    ),
    ("--inbox-answered-fixture", CaptureFixture::InboxAnswered),
    (
        "--unavailable-model-fixture",
        CaptureFixture::UnavailableModel,
    ),
    ("--project-home-fixture", CaptureFixture::ProjectHome),
    (
        "--project-home-site-reference-fixture",
        CaptureFixture::ProjectHomeSiteReference,
    ),
    (
        "--completed-results-fixture",
        CaptureFixture::CompletedResults,
    ),
    (
        "--completed-result-markdown-fixture",
        CaptureFixture::CompletedResultMarkdown,
    ),
    (
        "--routine-page-failure-fixture",
        CaptureFixture::RoutinePageFailure,
    ),
    ("--routine-result-fixture", CaptureFixture::RoutineResult),
    ("--routine-restart-fixture", CaptureFixture::RoutineRestart),
    ("--skill-folders-fixture", CaptureFixture::SkillFolders),
    ("--sidebar-fixture", CaptureFixture::Sidebar),
    ("--busy-seat-send-fixture", CaptureFixture::BusySeatSend),
    ("--delegation-fixture", CaptureFixture::Delegation),
    ("--host-delegation-fixture", CaptureFixture::HostDelegation),
    ("--ask-user-result-fixture", CaptureFixture::AskUserResult),
    ("--saved-summary-fixture", CaptureFixture::SavedSummary),
    ("--away-long-fixture", CaptureFixture::AwayLong),
    ("--away-empty-fixture", CaptureFixture::AwayEmpty),
    ("--away-fixture", CaptureFixture::Away),
    (
        "--away-site-reference-fixture",
        CaptureFixture::AwaySiteReference,
    ),
];

fn parse_args(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(CaptureFixture, PathBuf), ()> {
    let first = args.next().ok_or(())?;
    let flag = first.to_str();
    let (fixture, root) = match FIXTURE_FLAGS.iter().find(|(name, _)| Some(*name) == flag) {
        Some((_, fixture)) => (*fixture, args.next().map(PathBuf::from).ok_or(())?),
        None if flag.is_some_and(|value| value.starts_with('-')) => return Err(()),
        None => (CaptureFixture::Standard, PathBuf::from(first)),
    };
    if args.next().is_some() {
        return Err(());
    }
    Ok((fixture, root))
}

fn print_usage() {
    let flags: Vec<_> = FIXTURE_FLAGS.iter().map(|(flag, _)| *flag).collect();
    eprintln!(
        "usage: capture_seed [{}] <empty-scratch-dir>",
        flags.join("|")
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep one fixture's setup, population, and teardown in lifecycle order."
)]
async fn seed(
    root: &std::path::Path,
    requested_fixture: CaptureFixture,
) -> Result<String, Box<dyn std::error::Error>> {
    let fixture = match requested_fixture {
        CaptureFixture::ProjectHomeSiteReference => CaptureFixture::ProjectHome,
        CaptureFixture::AwaySiteReference => CaptureFixture::Away,
        fixture => fixture,
    };
    let release_review_reference = requested_fixture != fixture;
    let sidebar_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar | CaptureFixture::ProjectHome
    );
    let todo_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar
            | CaptureFixture::ToolRows
            | CaptureFixture::SkillActivity
            | CaptureFixture::QueuedMessage
    );
    #[cfg(windows)]
    let _protected_data_root = if matches!(
        fixture,
        CaptureFixture::SkillFolders | CaptureFixture::RoutineRestart
    ) {
        Some(hull_runtime::prepare_data_root(root)?)
    } else {
        None
    };
    fs::create_dir_all(root)?;
    let project_root = if release_review_reference {
        let path = root.join("Release review");
        fs::create_dir(&path)?;
        path.canonicalize()?
    } else {
        root.canonicalize()?
    };
    let requested_project = ProjectId::new();
    let store = Store::open(root.join("hull.sqlite"))?;
    if fixture == CaptureFixture::EmptyHull {
        return Ok(format!("seeded empty Hull data in {}", root.display()));
    }
    let project = store.create_project(
        requested_project,
        if release_review_reference {
            "Release review"
        } else if fixture == CaptureFixture::ProjectHome {
            "Capture project"
        } else if fixture == CaptureFixture::AwayLong {
            "Hull workspace for provider integration, shared agent conversations, scheduled routines, decisions, and release readiness"
        } else {
            "Hull"
        },
        &project_root,
    )?;
    drop(store);
    let runtime = Runtime::open_local(root).await?;
    runtime.pin_project_roots().await?;
    let project = match project {
        hull_core::ProjectCreationOutcome::Created(project)
        | hull_core::ProjectCreationOutcome::AlreadyExists(project) => project,
    };
    fs::write(root.join("project-id"), project.as_uuid().to_string())?;

    if matches!(
        fixture,
        CaptureFixture::CompletedResults | CaptureFixture::CompletedResultMarkdown
    ) {
        let outcome = if fixture == CaptureFixture::CompletedResultMarkdown {
            let mut body = String::from(concat!(
                "## Release review notes\n\n",
                "- **Checks passed** for the synthetic release.\n",
                "- Recorded the `release-notes.md` checklist.\n\n",
                "See the [example checklist](https://example.invalid/checklist).\n\n",
            ));
            let tail = "\n\nEnd of the Markdown release review.";
            body.push_str(
                &"The reviewer checked the build and saved the synthetic release notes. "
                    .repeat(32),
            );
            // The fixture is ASCII, so byte and character lengths agree.
            body.truncate(2140 - tail.len());
            body.push_str(tail);
            body
        } else {
            "Both evidence references are ready.".to_owned()
        };
        seed_completed_result(&runtime, root, project, outcome).await?;
        return Ok(format!(
            "seeded completed-result evidence in {}",
            root.display()
        ));
    }

    if fixture == CaptureFixture::RoutineResult {
        routine::seed_result(&runtime, root, project).await?;
        routine::set_destination(root, project)?;
        return Ok(format!("seeded a routine result in {}", root.display()));
    }

    if fixture == CaptureFixture::RoutineRestart {
        routine::seed_restart(&runtime, root, project).await?;
        runtime.shutdown(ShutdownMode::Drain).await?;
        return Ok(format!(
            "seeded routine restart scenarios in {}",
            root.display()
        ));
    }

    if fixture == CaptureFixture::RoutinePageFailure {
        routine::seed_page_failure(&runtime, root, project).await?;
        runtime.shutdown(ShutdownMode::Drain).await?;
        routine::corrupt_second_page(root, project)?;
        return Ok(format!(
            "seeded a routine page failure in {}",
            root.display()
        ));
    }

    let seat_ids = create_capture_seats(&runtime, project, requested_fixture).await?;
    if fixture == CaptureFixture::SkillFolders {
        for index in 1..=5 {
            let path = root.join(format!("capture-skill-folder-{index}"));
            fs::create_dir_all(&path)?;
            runtime
                .register_skill_source(hull_runtime::SkillSourceScope::User, &path)
                .await?;
        }
    }
    if sidebar_fixture && !release_review_reference {
        author_sidebar_pods(root)?;
        runtime.project_roster(project, seat_ids.len()).await?;
    }
    let lead = if fixture == CaptureFixture::Delegation {
        Some(
            runtime
                .ensure_default_project_lead(project)
                .await?
                .designation
                .seat
                .ok_or("project lead was not provisioned")?,
        )
    } else {
        None
    };
    let failed_image = if fixture == CaptureFixture::FailedImageEdit {
        Some(
            runtime
                .write_image_attachment(
                    include_bytes!("../../../../scripts/ui-capture/failed-image.png").to_vec(),
                    "image/png".into(),
                )
                .await?,
        )
    } else {
        None
    };
    runtime.shutdown(ShutdownMode::Drain).await?;
    let store = Store::open(root.join("hull.sqlite"))?;
    if let Some(lead) = reference_sticker(requested_fixture, "Lead") {
        store.ensure_project_lead(project, lead, None)?;
    }
    if fixture == CaptureFixture::UnavailableModel {
        let seat = seat_ids
            .iter()
            .find_map(|(name, seat)| (*name == "Builder").then_some(*seat))
            .ok_or("missing synthetic Builder seat")?;
        store.set_seat_model(
            project,
            seat,
            hull_core::SeatModelRoute::new("capture-missing-route")?,
        )?;
    }
    let mut transcript_seat = None;
    for ((_, _, task_title), (_, seat)) in SEATS.iter().zip(&seat_ids) {
        if let Some(title) = task_title {
            let task = TaskId::new();
            store.create_task(project, task, title, *seat)?;
            transcript_seat.get_or_insert((*seat, task));
        }
    }
    let away_interval = if matches!(fixture, CaptureFixture::Away | CaptureFixture::AwayLong) {
        Some(set_presence(&store, PresenceMode::Away, None)?)
    } else {
        None
    };

    let project_home_scope = if sidebar_fixture {
        Some(seed_sidebar_fixture(&store, project)?)
    } else {
        None
    };
    let (seat, task) = transcript_seat.ok_or("no seat with a task")?;
    seed_transcript(&store, project, seat, task, fixture)?;
    if let Some(artifact) = failed_image {
        let run = RunId::new();
        store.begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "capture-image-route".to_owned(),
            model: "scripted-model".to_owned(),
        })?;
        store.append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::User,
                vec![
                    ContentBlock::Text {
                        text: "Review this image.".into(),
                    },
                    ContentBlock::Image { artifact },
                ],
            ),
        )?;
        store.finish_run(run, RunState::Failed, seat, None)?;
        fs::write(root.join("failed-image-run-id"), run.as_uuid().to_string())?;
    }
    if let Some(lead) = lead {
        let lead_task = TaskId::new();
        store.create_task(project, lead_task, "Review release notes", lead)?;
        seed_transcript(&store, project, lead, lead_task, fixture)?;
    }
    let mut questions = if todo_fixture
        || matches!(
            fixture,
            CaptureFixture::AwayEmpty
                | CaptureFixture::CodeBlock
                | CaptureFixture::LargeCodeBlock
                | CaptureFixture::MarkdownQuote
        ) {
        Vec::new()
    } else {
        seed_questions(&store, project, &seat_ids, None)?
    };
    if fixture == CaptureFixture::InboxAnswered {
        let (request, _) = questions.first().ok_or("missing synthetic question")?;
        let option = request
            .response_options
            .first()
            .ok_or("missing synthetic option")?;
        store.answer_decision(hull_store::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision: request.id,
                command: hull_core::CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: hull_core::DecisionValue::Text(option.label.clone()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })?;
    }
    if fixture == CaptureFixture::InboxHandling {
        seed_question(
            &store,
            Scope::new(project, None, None)?,
            seat,
            "Which audit item should the team handle next?",
            &["Review the current work", "Choose another item"],
        )?;
    }
    if fixture == CaptureFixture::AwayLong {
        for batch in 2..=10 {
            questions.extend(seed_questions(&store, project, &seat_ids, Some(batch))?);
        }
    }
    if fixture == CaptureFixture::AwayEmpty {
        let interval = set_presence(&store, PresenceMode::Away, None)?;
        set_presence(&store, PresenceMode::Present, Some(interval))?;
    }
    if fixture == CaptureFixture::ProjectHome {
        let designer = seat_ids
            .iter()
            .find_map(|(name, seat)| (*name == "Designer").then_some(*seat))
            .ok_or("project-home fixture is missing Designer")?;
        let failed_task = TaskId::new();
        let scope =
            project_home_scope.ok_or("project-home fixture is missing its mission scope")?;
        store.create_work(CreateWorkInput {
            task: failed_task,
            scope,
            title: "Resolve the failed review check".to_owned(),
            outcome: "Confirm the review checklist is complete".to_owned(),
            done_condition: "The checklist has a passing review result".to_owned(),
            owner: designer,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })?;
        seed_failed_project_run(&store, designer, failed_task, scope)?;
        // One question inside the mission so its row, page and slice show a waiting count.
        seed_question(
            &store,
            scope,
            designer,
            "Should seats group by team or by role?",
            &["By team", "By role"],
        )?;
    }
    if let Some(interval) = away_interval {
        set_presence(&store, PresenceMode::Present, Some(interval))?;
    }
    let summary = format_seed_summary(root, project, fixture, questions.len());
    Ok(summary)
}

async fn seed_completed_result(
    runtime: &Runtime,
    root: &std::path::Path,
    project: ProjectId,
    outcome: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let seat = SeatId::new();
    runtime
        .create_seat(project, seat, "Reviewer".into(), "reviewer".into())
        .await?;
    let task = TaskId::new();
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None)?,
            title: "Review release evidence".into(),
            outcome: "Record notes and archive".into(),
            done_condition: "Both evidence references are present".into(),
            owner: seat,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .await?;
    let run = RunId::new();
    let text = format!(
        "Release review notes. {}\n\nEnd of the release review.",
        "The reviewer confirmed the saved result and recorded the checks. ".repeat(32)
    );
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text }],
    )
    .with_sender_label("Reviewer".into());
    let conversation = runtime
        .write_work_evidence_artifact(project, run, &message)
        .await?;
    let path = hull_core::ProjectRelativePath::new(format!("{project}/archive.zip"))?;
    let bytes = [
        0x50, 0x4b, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    fs::write(root.join("artifacts").join(path.as_str()), bytes)?;
    let archive = hull_core::ArtifactRef {
        path,
        content_hash: hull_core::ContentHash::sha256(&bytes),
        media_type: Some("application/zip".into()),
    };
    runtime.shutdown(ShutdownMode::Drain).await?;
    let store = Store::open(root.join("hull.sqlite"))?;
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat,
        route_id: "capture".into(),
        model: "capture".into(),
    })?;
    store.declare_work_completed(
        task,
        run,
        AttemptId::FIRST,
        seat,
        outcome,
        vec![conversation, archive],
    )?;
    store.finish_run(run, RunState::Completed, seat, None)?;
    fs::write(
        root.join("last-destination.json"),
        serde_json::to_vec(&serde_json::json!({
            "destination": "ProjectHome", "project": project, "seat": null
        }))?,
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
    let transcript_count = if matches!(
        fixture,
        CaptureFixture::CodeBlock | CaptureFixture::LargeCodeBlock | CaptureFixture::MarkdownQuote
    ) {
        1
    } else {
        TRANSCRIPT.len()
            + usize::from(matches!(fixture, CaptureFixture::BusySeatSend))
            + usize::from(fixture == CaptureFixture::ToolRows) * 11
            + usize::from(fixture == CaptureFixture::SkillActivity) * 2
            + usize::from(fixture == CaptureFixture::QueuedMessage) * 2
            + usize::from(matches!(
                fixture,
                CaptureFixture::AskUserResult | CaptureFixture::SavedSummary
            ))
            + usize::from(fixture == CaptureFixture::Standard)
    };
    format!(
        "seeded {} with project {project}, {} seats, {} transcript messages, {} open questions{}",
        root.display(),
        SEATS.len(),
        transcript_count,
        question_count.saturating_add(usize::from(fixture == CaptureFixture::InboxHandling)),
        if matches!(
            fixture,
            CaptureFixture::CodeBlock | CaptureFixture::LargeCodeBlock
        ) {
            ", transcript code-block capture data"
        } else if fixture == CaptureFixture::MarkdownQuote {
            ", transcript Markdown quote capture data"
        } else if matches!(fixture, CaptureFixture::ProjectHome) {
            ", synthetic Project Home capture data"
        } else if matches!(fixture, CaptureFixture::AskUserResult) {
            ", simulated ask_user result"
        } else if matches!(fixture, CaptureFixture::SavedSummary) {
            ", simulated saved compaction summary"
        } else if matches!(fixture, CaptureFixture::BusySeatSend) {
            ", simulated post-send message to a busy seat"
        } else if fixture == CaptureFixture::ToolRows {
            ", synthetic Running, success, Failed, Denied, and long-title tool rows"
        } else if fixture == CaptureFixture::SkillActivity {
            ", synthetic loaded skill activity"
        } else if fixture == CaptureFixture::QueuedMessage {
            ", synthetic queued message activity"
        } else if matches!(fixture, CaptureFixture::Away) {
            ", returned from an away interval"
        } else {
            ""
        }
    )
}

async fn create_capture_seats(
    runtime: &Runtime,
    project: ProjectId,
    fixture: CaptureFixture,
) -> Result<Vec<(&'static str, SeatId)>, Box<dyn std::error::Error>> {
    let mut seat_ids = Vec::new();
    for (name, role, _) in SEATS {
        let seat = reference_sticker(fixture, name).unwrap_or_else(SeatId::new);
        seat_ids.push((*name, seat));
        runtime
            .create_seat(project, seat, (*name).into(), (*role).into())
            .await?;
    }
    Ok(seat_ids)
}

fn reference_sticker(fixture: CaptureFixture, name: &str) -> Option<SeatId> {
    let (symbol, tone) = match (fixture, name) {
        (CaptureFixture::InboxSiteReference, "Builder") => (24, 2), // palette, violet
        (CaptureFixture::InboxSiteReference, "Reviewer") => (11, 1), // scan-search, teal
        (CaptureFixture::InboxSiteReference, "Designer") => (6, 3), // package, amber
        (CaptureFixture::InboxSiteReference, "Researcher") => (34, 1), // clipboard-list, teal
        (CaptureFixture::InboxSiteReference, "Lead") => (12, 0),    // git-compare, blue
        (CaptureFixture::ProjectHomeSiteReference, "Builder") => (15, 2), // bug, violet
        (CaptureFixture::ProjectHomeSiteReference, "Reviewer") => (9, 1), // scan-eye, teal
        (CaptureFixture::ProjectHomeSiteReference, "Designer") => (32, 3), // target, amber
        (CaptureFixture::ProjectHomeSiteReference, "Researcher") => (25, 1), // paintbrush, teal
        (CaptureFixture::ProjectHomeSiteReference, "Lead") => (39, 3), // git-branch, amber
        (CaptureFixture::AwaySiteReference, "Builder") => (23, 2),  // lightbulb, violet
        (CaptureFixture::AwaySiteReference, "Reviewer") => (17, 4), // compass, rose
        (CaptureFixture::AwaySiteReference, "Designer") => (41, 1), // server, teal
        (CaptureFixture::AwaySiteReference, "Researcher") => (16, 0), // telescope, blue
        (CaptureFixture::AwaySiteReference, "Lead") => (15, 2),     // bug, violet
        _ => return None,
    };
    Some(reference_seat_id(symbol, tone))
}

/// Gives the published reference stable symbol and tone picks without changing app defaults.
fn reference_seat_id(symbol_index: u64, tone_index: u64) -> SeatId {
    let tone_quotient = (tone_index + 3) % 5;
    let random_low_bits = (1_u64 << 63) | (tone_quotient * 64 + symbol_index);
    let uuid =
        uuid::Uuid::from_u128((0x0190_0000_0000_7000_u128 << 64) | u128::from(random_low_bits));
    SeatId::from_uuid(uuid)
}

fn author_sidebar_pods(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let path = root.join(".hull/team.toml");
    let mut team: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
    let build = PodId::new().to_string();
    let review = PodId::new().to_string();
    let seats = team
        .get_mut("seats")
        .and_then(toml::Value::as_array_mut)
        .ok_or("sidebar fixture is missing authored seats")?;
    for (name, pod) in [
        ("Builder", &build),
        ("Reviewer", &review),
        ("Designer", &review),
    ] {
        let seat = seats
            .iter_mut()
            .filter_map(toml::Value::as_table_mut)
            .find(|seat| seat.get("name").and_then(toml::Value::as_str) == Some(name))
            .ok_or_else(|| format!("sidebar fixture is missing {name}"))?;
        seat.insert("pod_id".into(), pod.clone().into());
    }
    let pods = [(build, "Build team"), (review, "Review team")]
        .into_iter()
        .map(|(id, name)| {
            toml::Value::Table(toml::Table::from_iter([
                ("id".to_owned(), id.into()),
                ("name".to_owned(), name.into()),
            ]))
        })
        .collect();
    team.insert("pods".into(), toml::Value::Array(pods));
    fs::write(path, toml::to_string(&team)?)?;
    Ok(())
}

fn seed_sidebar_fixture(
    store: &Store,
    project: ProjectId,
) -> Result<Scope, Box<dyn std::error::Error>> {
    let mission = MissionId::new();
    store.create_mission(CreateMissionInput {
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
        project,
        mission: second_mission,
        name: "User model".into(),
        goal: None,
        done_condition: None,
    })?;
    store.create_slice(CreateSliceInput {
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
    store.finish_run(run, RunState::Failed, seat, None)?;
    Ok(())
}

#[expect(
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
    if fixture == CaptureFixture::HostDelegation {
        return seed_host_delegation(store);
    }
    if fixture == CaptureFixture::OlderRuns {
        for text in [
            "The vault passphrase is saffron-lantern-42.",
            "Noted, nothing else is needed from that.",
            "Thanks, moving on to the migration.",
        ] {
            let earlier = RunId::new();
            store.begin_run(&hull_store::NewRun {
                id: earlier,
                target: hull_core::RunTarget::Project {
                    project: Scope::new(project, None, None)?.project(),
                    task,
                },
                seat,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })?;
            store.append_transcript(
                earlier,
                AttemptId::FIRST,
                &Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
            )?;
            store.finish_run(earlier, RunState::Completed, seat, None)?;
        }
    }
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
        store.append_transcript(run, attempt, &message)?;
        Ok(())
    };
    let mut last_message = None;
    let long_run: Vec<(Role, String)> = (0..1500)
        .map(|n| {
            let role = if n % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            let first = if n == 0 {
                " The vault passphrase is saffron-lantern-42."
            } else {
                ""
            };
            (
                role,
                format!(
                    "Long run message {n}.{first} The reply keeps going so a page holds many rows."
                ),
            )
        })
        .collect();
    let transcript: Vec<(Role, &str)> = if fixture == CaptureFixture::LongRun {
        long_run
            .iter()
            .map(|(role, text)| (*role, text.as_str()))
            .collect()
    } else if fixture == CaptureFixture::LargeCodeBlock {
        Vec::new()
    } else if fixture == CaptureFixture::CodeBlock {
        vec![(Role::Assistant, CODE_BLOCK_MESSAGE)]
    } else if fixture == CaptureFixture::MarkdownQuote {
        vec![(Role::Assistant, MARKDOWN_QUOTE_MESSAGE)]
    } else if fixture == CaptureFixture::Delegation {
        Vec::new()
    } else {
        TRANSCRIPT
            .iter()
            .copied()
            .chain(
                matches!(fixture, CaptureFixture::BusySeatSend)
                    .then_some((Role::User, BUSY_SEAT_SEND_MESSAGE)),
            )
            .collect()
    };
    for (role, text) in transcript {
        let id = MessageId::new();
        let message = Message::new(id, role, vec![ContentBlock::Text { text: text.into() }]);
        commit_message(message)?;
        last_message = Some(id);
    }
    if fixture == CaptureFixture::LargeCodeBlock {
        let code = format!(
            "```rust\nif item.is_focused() {{\n    show_focus_ring();\n    request_repaint();\n}}{}/* {} */\n```",
            " ".repeat(160),
            "x".repeat(16 * 1024)
        );
        commit_message(Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text { text: code }],
        ))?;
    }
    if fixture == CaptureFixture::ToolRows {
        seed_tool_rows(store, run, attempt)?;
    }
    if fixture == CaptureFixture::SkillActivity {
        let call = ToolCall::new(
            ToolCallId::new(),
            "skill",
            serde_json::json!({"name": "project-review"}),
        )?;
        let call_id = call.id();
        commit_message(Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ))?;
        commit_message(Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call_id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: "# project-review\nSource: /scratch/project-review/SKILL.md\n\nReview changes and report the result.".into(),
                    }],
                },
            ))],
        ))?;
    }
    if fixture == CaptureFixture::QueuedMessage {
        let call = ToolCall::new(
            ToolCallId::new(),
            "send_message",
            serde_json::json!({"to": "Hull lead", "text": "Please review the release notes and report any blockers."}),
        )?;
        let call_id = call.id();
        commit_message(Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        ))?;
        commit_message(Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call_id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: serde_json::json!({"recipient": "Hull lead"}).to_string(),
                    }],
                },
            ))],
        ))?;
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
    if matches!(fixture, CaptureFixture::Delegation) {
        return seed_delegation_run(store, run, seat);
    }
    let items = capture_seed_todo_items();
    store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
        seat,
        run,
        attempt: hull_core::AttemptId::FIRST,
        owner: seat,
        expected_revision: 0,
        content: TodoPlanContent { items },
    })?;
    if fixture == CaptureFixture::FailedImageEdit {
        store.finish_run(run, RunState::Interrupted, seat, None)?;
    } else if matches!(
        fixture,
        CaptureFixture::ToolRows | CaptureFixture::SkillActivity | CaptureFixture::QueuedMessage
    ) {
        store.finish_run(run, hull_core::RunState::Completed, seat, None)?;
    }
    Ok(())
}

/// Seeds the Hull-root chat: a host run that delegates to Reviewer, the same messages the seat fixture shows.
fn seed_host_delegation(store: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let run = RunId::new();
    let seat = SeatId::HULL_LEAD;
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Host,
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    })?;
    seed_delegation_run(store, run, seat)
}

/// Seeds one completed Builder-to-Reviewer delegation. Finishing the run keeps the seat out of the interrupted state.
fn seed_delegation_run(
    store: &Store,
    run: RunId,
    seat: SeatId,
) -> Result<(), Box<dyn std::error::Error>> {
    let attempt = AttemptId::FIRST;
    let call_id = ToolCallId::new();
    let call = ToolCall::new(
        call_id,
        "send_message",
        serde_json::json!({ "to": "Reviewer", "message": DELEGATION_REQUEST }),
    )?;
    let messages = [
        text_message(Role::User, DELEGATION_REQUEST),
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "I'll send this to Reviewer and report back.".into(),
                },
                ContentBlock::ToolCall(call),
            ],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call_id,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: serde_json::json!({"recipient": "Reviewer"}).to_string(),
                    }],
                },
            ))],
        ),
        text_message(
            Role::Assistant,
            "Reviewer is checking the release notes now.",
        ),
        text_message(Role::User, RELAYED_REPLY)
            .with_sender_label("Reviewer".to_owned())
            .with_display_text(RELAYED_REPLY.to_owned()),
    ];
    for message in &messages {
        store.append_transcript(run, attempt, message)?;
    }
    store.finish_run(run, RunState::Completed, seat, None)?;
    Ok(())
}

fn text_message(role: Role, text: &str) -> Message {
    Message::new(
        MessageId::new(),
        role,
        vec![ContentBlock::Text { text: text.into() }],
    )
}

fn seed_tool_rows(
    store: &Store,
    run: RunId,
    attempt: AttemptId,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_list = r#"[{"id":"p1","name":"Garden"},{"id":"p2","name":"Studio"},{"id":"p3","name":"Field guide"},{"id":"p4","name":"Home"}]"#;
    let calls = [
        (
            "project.read_file",
            serde_json::json!({"path": "README.md"}),
            None,
        ),
        (
            "send_message",
            serde_json::json!({"to": "Hull lead", "text": "Please review the project plan."}),
            Some(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: serde_json::json!({"recipient": "Hull lead"}).to_string(),
                }],
            }),
        ),
        (
            "list_projects",
            serde_json::json!({}),
            Some(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: project_list.into(),
                }],
            }),
        ),
        (
            "run_checks",
            serde_json::json!({}),
            Some(ToolOutcome::Error {
                code: "checks_failed".into(),
                message: "The validation command returned a non-zero exit status.".into(),
            }),
        ),
        (
            "run_checks",
            serde_json::json!({}),
            Some(ToolOutcome::Denied {
                reason: "The project policy denied this action.".into(),
            }),
        ),
        (
            "project.read_file",
            serde_json::json!({
                "path": "reports/2026/releases/alpha/long-review/final/very-long-release-acceptance-notes.md"
            }),
            Some(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "Release review notes are ready.".into(),
                }],
            }),
        ),
    ];
    for (name, arguments, outcome) in calls {
        let call = ToolCall::new(ToolCallId::new(), name, arguments)?;
        let call_id = call.id();
        let call_message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        store.append_transcript(run, attempt, &call_message)?;
        if let Some(outcome) = outcome {
            let result_message = Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(call_id, outcome))],
            );
            store.append_transcript(run, attempt, &result_message)?;
        }
    }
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
    batch: Option<usize>,
) -> Result<Vec<(DecisionRequest, SeatId)>, Box<dyn std::error::Error>> {
    let mut requests = Vec::new();
    for (asker, question, options) in QUESTIONS {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (name == asker).then_some(*id))
            .ok_or("question asker is not a seeded seat")?;
        let question = batch.map_or_else(
            || (*question).to_owned(),
            |batch| format!("{question} (batch {batch})"),
        );
        let request = seed_question(
            store,
            Scope::new(project, None, None)?,
            seat,
            &question,
            options,
        )?;
        requests.push((request, seat));
    }
    Ok(requests)
}

/// Opens one question at its asking seat; capture scenarios decide when to route it.
fn seed_question(
    store: &Store,
    scope: Scope,
    seat: SeatId,
    question: &str,
    options: &[&str],
) -> Result<DecisionRequest, Box<dyn std::error::Error>> {
    let created_at = Timestamp::now();
    let request = DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(scope),
        created_at,
        origin: DecisionOrigin {
            task: None,
            requester: seat,
        },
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
    store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(seat),
        owner: seat,
        request: request.clone(),
    })?;
    Ok(request)
}
