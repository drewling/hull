//! Seeds a scratch Hull data directory with real Runtime records for native UI captures.
//!
//! Run `cargo run -p hull-runtime --example capture_seed -- <empty-scratch-dir>`, then launch the
//! app with `--data-dir <dir>`. It writes one project, several seats with task titles, and one
//! seat whose task has a committed transcript. Nothing is faked in the app: every row comes from
//! the Store through the Runtime, the same path a real workspace uses.

#[path = "capture_seed/loop_stop_retry.rs"]
mod loop_stop_retry;
#[path = "capture_seed/recently_done.rs"]
mod recently_done;
#[path = "capture_seed/root_preflight.rs"]
mod root_preflight;

use futures_util::stream;
use hull_core::{
    Actor, AnswerOrigin, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState,
    BlockedWorkContext, BlockedWorkItem, CommandId, ContentBlock, ContentHash, DecisionAnswer,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Generation,
    LearningControls, Message, MessageId, MissionId, ModelProposalReplayKey, ModelScope,
    ModelSource, ModelSourceId, PinnedAction, PodId, ProjectId, ProjectRelativePath, QueueItemId,
    ReviewLink, Role, RunContext, RunId, RunState, Scope, SeatId, SliceId, SourcePermissions,
    SourceRevision, SourceStatus, TaskId, Timestamp, TodoItem, TodoItemId, TodoPlanContent,
    TodoStatus, UserModelProposalId, UserModelRevisionId,
};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
    ProviderId, ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{
    CreateMissionInput, CreatePodInput, CreateSliceInput, DecisionReadContext,
    GenerateDecisionProposalInput, ProjectLeadState, ProviderRegistration, RewriteUserModelInput,
    Runtime, RuntimeCommand, SetSeatPodInput, ShutdownMode, TransitionDecisionProposalInput,
    WorkExecutionInputV1,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput,
    ProjectMutationAfterImage, ProposalTerminalTransition, ReplaceSeatTodoPlanInput, Store,
};
use std::{
    fs,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const CAPTURE_ROUTE: &str = "capture-proposal-route";
const REWRITE_OUTPUT: &str = r#"{"beliefs":[{"dimension":"Priorities","condition":"when choosing between clear options","belief":"prefers the reversible option","supporting":[0],"counterexamples":[],"uncertainty":"Supported"}],"insufficient_dimensions":["Tradeoffs","Risk","Taste","Communication"]}"#;
const PROPOSAL_OUTPUT: &str = r#"{"selected_option":0,"payload":{"kind":"choose","value":{"value":{"kind":"text","value":"keep"}}},"basis":"The cited choice supports keeping the current choice in this instance, while preserving room to revise it as new evidence arrives.","evidence":[0,1,2]}"#;
const LONG_PROPOSAL_OUTPUT: &str = r#"{"selected_option":0,"payload":{"kind":"choose","value":{"value":{"kind":"text","value":"keep the established direction while making the rollout reversible"}}},"basis":"The cited choice supports keeping the established direction for this release, but the decision should remain reversible. Preserve the existing interface while the missing cost data is collected, document the assumption in the project summary, and set a clear review point before expanding the rollout. This avoids delaying the current work while ensuring new evidence can change the decision without requiring a broad rewrite.","evidence":[0,1,2]}"#;
const ABSTAIN_OUTPUT: &str =
    r#"{"abstain":true,"reason":"The available examples do not settle this choice yet."}"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UndoFixtureMode {
    Success,
    Conflict,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureFixture {
    Standard,
    Proposal { single_option: bool },
    Todo { stress: bool },
    Undo(UndoFixtureMode),
    Approve,
    ResolveBlock,
    Sidebar,
    RootlessProject,
    RevokedLead,
    RecentlyDone,
    ReviewLinks,
    PortableProject,
    LoopStopRetry,
}

struct CaptureProvider(AtomicUsize);

impl Provider for CaptureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn count_input_tokens(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async { Ok(100) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let output = if request.max_output_tokens() == Some(1_024) {
            let index = self.0.fetch_add(1, Ordering::SeqCst);
            if index == 3 {
                ABSTAIN_OUTPUT
            } else if index == 6 {
                LONG_PROPOSAL_OUTPUT
            } else {
                PROPOSAL_OUTPUT
            }
        } else {
            REWRITE_OUTPUT
        };
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(output.to_owned())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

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
    if let Err(error) = root_preflight::validate(&root, fixture == CaptureFixture::LoopStopRetry) {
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
        Some("--proposal-fixture") => (
            CaptureFixture::Proposal {
                single_option: false,
            },
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--single-option-proposal-fixture") => (
            CaptureFixture::Proposal {
                single_option: true,
            },
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--todo-fixture") => (
            CaptureFixture::Todo { stress: false },
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--todo-stress-fixture") => (
            CaptureFixture::Todo { stress: true },
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--undo-success-fixture") => (
            CaptureFixture::Undo(UndoFixtureMode::Success),
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--undo-conflict-fixture") => (
            CaptureFixture::Undo(UndoFixtureMode::Conflict),
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--approve-fixture") => (
            CaptureFixture::Approve,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--resolve-block-fixture") => (
            CaptureFixture::ResolveBlock,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--sidebar-fixture") => (
            CaptureFixture::Sidebar,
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
        Some("--recently-done-fixture") => (
            CaptureFixture::RecentlyDone,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--review-links-fixture") => (
            CaptureFixture::ReviewLinks,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--portable-project-fixture") => (
            CaptureFixture::PortableProject,
            args.next().map(PathBuf::from).ok_or(())?,
        ),
        Some("--loop-stop-retry-fixture") => (
            CaptureFixture::LoopStopRetry,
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
        "usage: capture_seed [--proposal-fixture|--single-option-proposal-fixture|--todo-fixture|--todo-stress-fixture|--undo-success-fixture|--undo-conflict-fixture|--approve-fixture|--resolve-block-fixture|--sidebar-fixture|--rootless-project-fixture|--revoked-lead-fixture|--recently-done-fixture|--review-links-fixture|--portable-project-fixture|--loop-stop-retry-fixture] <empty-scratch-dir>\n  --loop-stop-retry-fixture requires a path that does not already exist"
    );
}

#[allow(clippy::too_many_lines)] // Keep one fixture's setup, population, and teardown in lifecycle order.
async fn seed(
    root: &std::path::Path,
    fixture: CaptureFixture,
) -> Result<String, Box<dyn std::error::Error>> {
    if fixture == CaptureFixture::LoopStopRetry {
        return loop_stop_retry::seed(root).await;
    }
    if fixture == CaptureFixture::PortableProject {
        return seed_portable_project(root).await;
    }
    let proposal_fixture = matches!(fixture, CaptureFixture::Proposal { .. });
    let sidebar_fixture = matches!(
        fixture,
        CaptureFixture::Sidebar | CaptureFixture::RootlessProject | CaptureFixture::RevokedLead
    );
    let recently_done_fixture = matches!(fixture, CaptureFixture::RecentlyDone);
    let review_links_fixture = matches!(fixture, CaptureFixture::ReviewLinks);
    let todo_fixture =
        matches!(fixture, CaptureFixture::Todo { .. }) || sidebar_fixture || recently_done_fixture;
    let todo_stress_fixture = matches!(fixture, CaptureFixture::Todo { stress: true });
    let single_option_fixture = matches!(
        fixture,
        CaptureFixture::Proposal {
            single_option: true
        }
    );
    let undo_fixture = match fixture {
        CaptureFixture::Undo(mode) => Some(mode),
        _ => None,
    };
    let approve_fixture = matches!(fixture, CaptureFixture::Approve);
    let resolve_block_fixture = matches!(fixture, CaptureFixture::ResolveBlock);
    fs::create_dir_all(root)?;
    let project = ProjectId::new();
    fs::write(root.join("project-id"), project.as_uuid().to_string())?;
    let store = Store::open(root.join("hull.sqlite"))?;
    let artifacts = root.join("artifacts");
    let route_source = capture_route_source()?;
    let runtime = create_capture_runtime(&store, &artifacts, proposal_fixture)?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Hull".into(),
            root: if fixture == CaptureFixture::RootlessProject {
                None
            } else {
                Some(root.to_path_buf())
            },
        })
        .await?;

    let (seat_ids, transcript_seat) = create_capture_seats(&runtime, &store, project).await?;

    if sidebar_fixture {
        seed_sidebar_fixture(&runtime, &store, project, &seat_ids).await?;
    }
    if recently_done_fixture {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (*name == "Builder").then_some(*id))
            .ok_or("Recently done fixture needs a Builder seat")?;
        recently_done::seed(&runtime, &artifacts, project, seat).await?;
    }

    if !proposal_fixture && !resolve_block_fixture && !review_links_fixture {
        let (seat, task) = transcript_seat.ok_or("no seat with a task")?;
        seed_transcript(
            &store,
            &artifacts,
            root,
            project,
            seat,
            task,
            todo_stress_fixture,
            undo_fixture,
        )?;
    }
    let questions = if todo_fixture {
        Vec::new()
    } else if review_links_fixture {
        seed_review_links_question(&store, root, &artifacts, project, &seat_ids)?
    } else {
        seed_questions(
            &store,
            project,
            &seat_ids,
            single_option_fixture,
            approve_fixture,
        )?
    };
    if resolve_block_fixture {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (*name == "Builder").then_some(*id))
            .ok_or("ResolveBlock fixture needs a Builder seat")?;
        seed_resolve_block_fixture(&runtime, &artifacts, project, seat).await?;
    }
    if proposal_fixture {
        Box::pin(seed_proposals(&runtime, project, route_source, &questions)).await?;
    }
    if matches!(fixture, CaptureFixture::RevokedLead) {
        seed_revoked_lead_fixture(&runtime, project).await?;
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

async fn seed_portable_project(
    root: &std::path::Path,
) -> Result<String, Box<dyn std::error::Error>> {
    fs::create_dir_all(root)?;
    let project = ProjectId::new();
    let lead = SeatId::new();
    let workspace = root.join("example-project");
    let manifest_dir = workspace.join(".hull");
    let instructions_dir = workspace.join("roles");
    fs::create_dir_all(&manifest_dir)?;
    fs::create_dir_all(&instructions_dir)?;
    fs::write(root.join("project-id"), project.as_uuid().to_string())?;
    let manifest = serde_json::json!({
        "version": 1,
        "project": {"id": project.to_string(), "name": "Example Project"},
        "project_lead_seat_id": lead.to_string(),
        "seats": [{
            "id": lead.to_string(),
            "name": "Builder",
            "role": "implementer",
            "instructions": "roles/builder.md"
        }],
        "pods": [],
        "missions": []
    });
    fs::write(
        manifest_dir.join("project.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    fs::write(
        instructions_dir.join("builder.md"),
        "Implement the project carefully and verify the result.",
    )?;

    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite"))?,
        root.join("artifacts"),
        vec![],
        vec![],
    )?;
    let imported = runtime
        .import_project_folder(workspace)
        .await?
        .ok_or("portable fixture folder was not imported")?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(format!(
        "imported portable project {} ({}) into {}",
        imported.name,
        imported.project,
        root.display()
    ))
}

fn format_seed_summary(
    root: &std::path::Path,
    project: ProjectId,
    fixture: CaptureFixture,
    question_count: usize,
) -> String {
    let proposal_fixture = matches!(fixture, CaptureFixture::Proposal { .. });
    let resolve_block_fixture = matches!(fixture, CaptureFixture::ResolveBlock);
    format!(
        "seeded {} with project {project}, {} seats, {} transcript messages, {} open questions{}",
        root.display(),
        SEATS.len(),
        if proposal_fixture || resolve_block_fixture {
            0
        } else {
            TRANSCRIPT.len()
        },
        question_count,
        if proposal_fixture {
            " and Store-admitted proposal capture data"
        } else if matches!(fixture, CaptureFixture::ReviewLinks) {
            " with typed review links"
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

async fn seed_resolve_block_fixture(
    runtime: &Runtime,
    artifacts: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), Box<dyn std::error::Error>> {
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None)?,
                title: "Reconnect the Builder terminal".into(),
                outcome: "Resume implementation after the PTY reconnects".into(),
                done_condition: "The Builder continues with the restored terminal".into(),
                first_obligation: obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await?;
    let input = WorkExecutionInputV1 {
        version: 1,
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Reconnect the terminal and continue the PTY integration.".into(),
            }],
        )],
    };
    let input_bytes = serde_json::to_vec(&input)?;
    let input_ref = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/resolve-block-input.json"))?,
        content_hash: ContentHash::sha256(&input_bytes),
        media_type: Some("application/json".into()),
    };
    let full_path = artifacts.join(input_ref.path.as_str());
    fs::create_dir_all(
        full_path
            .parent()
            .ok_or("input artifact path has no parent")?,
    )?;
    fs::write(full_path, &input_bytes)?;
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input: input_ref,
        })
        .await?;
    let owner_name = "capture-seed-resolve-block".to_owned();
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            owner_name.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await?;
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: obligation,
            expected_queue_version: 1,
            fence: owner.fence,
            reason: Some("Waiting for the PTY session to reconnect".into()),
        })
        .await?;
    let request = resolve_block_request(project, task, obligation, seat, owner.fence.generation)?;
    runtime
        .submit(RuntimeCommand::CreateDecision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            fence: owner.fence,
            request: request.clone(),
        }))
        .await?;
    runtime
        .submit(RuntimeCommand::AdvanceDecisionRoute(
            AdvanceDecisionRouteInput {
                command_id: CommandId::new(),
                decision: request.id,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(seat),
                fence: Some(owner.fence),
                user_override_reason: None,
            },
        ))
        .await?;
    runtime
        .release_owner(project, owner.fence, owner_name)
        .await?;
    Ok(())
}

fn resolve_block_request(
    project: ProjectId,
    task: TaskId,
    obligation: QueueItemId,
    seat: SeatId,
    requester_generation: Generation,
) -> Result<DecisionRequest, Box<dyn std::error::Error>> {
    let created_at = Timestamp::now();
    Ok(DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None)?,
        created_at,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(obligation),
            requester: seat,
            requester_generation,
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
            count: 1,
            items: vec![BlockedWorkItem {
                task: Some(task),
                obligation: Some(obligation),
                scope: Scope::new(project, None, None)?,
                summary: "Waiting for the PTY session to reconnect".into(),
            }],
            summary: "One blocked obligation".into(),
        },
        question_kind: DecisionQuestionKind::ResolveBlock,
        question: "Resume the Builder once the terminal is back?".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::ResolveBlock,
            label: "Resume work".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    })
}

fn capture_route_source() -> Result<SourceRevision, Box<dyn std::error::Error>> {
    Ok(SourceRevision::new(
        ProjectRelativePath::new("routes/capture-fixture.toml")?,
        ContentHash::sha256(b"explicit capture-only fake provider route"),
    ))
}

fn create_capture_runtime(
    store: &Store,
    artifacts: &std::path::Path,
    proposal_fixture: bool,
) -> Result<Runtime, Box<dyn std::error::Error>> {
    if !proposal_fixture {
        return Ok(Runtime::new(
            store.clone(),
            artifacts.to_path_buf(),
            vec![],
            vec![],
        )?);
    }
    let route = Route::new(
        RouteId::from(CAPTURE_ROUTE),
        ProviderId::from("capture-only-fake"),
        "https://capture.invalid",
        "capture-fixture",
        None,
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming].into_iter().collect(),
        },
    );
    Ok(Runtime::new(
        store.clone(),
        artifacts.to_path_buf(),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("capture-only-fake"),
            name: "Capture-only fake provider".into(),
            adapter: Arc::new(CaptureProvider(AtomicUsize::new(0))),
        }],
    )?)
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
) -> Result<(), Box<dyn std::error::Error>> {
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
            },
        })
        .await?;
    for name in ["Project tree", "Needs You and seats"] {
        runtime
            .submit(RuntimeCommand::CreateSlice {
                input: CreateSliceInput {
                    command_id: CommandId::new(),
                    parent: Scope::new(project, Some(mission), None)?,
                    slice: SliceId::new(),
                    name: name.into(),
                },
            })
            .await?;
    }
    let second_mission = MissionId::new();
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission: second_mission,
                name: "User model".into(),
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
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "The capture seed creates one coherent transcript fixture through the public Store API."
)]
fn seed_transcript(
    store: &Store,
    artifacts: &std::path::Path,
    root: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    stress_fixture: bool,
    undo_fixture: Option<UndoFixtureMode>,
) -> Result<(), Box<dyn std::error::Error>> {
    let operation = store.begin_project_operation(project)?;
    let fence = store
        .acquire_owner(
            seat,
            "capture-seed",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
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
        &operation.as_ref(),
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
            &operation.as_ref(),
        )?;
    }
    let items = capture_seed_todo_items(stress_fixture);
    store.replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
        command_id: CommandId::new(),
        project,
        seat,
        run,
        actor: Actor::Seat(seat),
        fence,
        expected_revision: 0,
        content: TodoPlanContent { items },
    })?;
    if let Some(mode) = undo_fixture {
        seed_undo_mutation_round(store, root, project, seat, run, fence, mode)?;
        let attempt = AttemptId::new();
        operation.bind_generation(run, attempt)?;
        store.start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "capture-only".to_owned(),
                route: "local-undo-fixture".to_owned(),
                model: "illustrative-sample".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )?;
        store.transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )?;
        store.transition_run(
            CommandId::new(),
            run,
            RunState::Completed,
            fence,
            &operation.as_ref(),
        )?;
        operation.complete_generation(store)?;
    }
    Ok(())
}

fn seed_undo_mutation_round(
    store: &Store,
    root: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    fence: hull_core::OwnerFence,
    mode: UndoFixtureMode,
) -> Result<(), Box<dyn std::error::Error>> {
    let long_path = ProjectRelativePath::new(
        "docs/release/notes/this-is-a-deliberately-long-path-for-the-undo-conflict-list.md",
    )?;
    let mut files = vec![(
        ProjectRelativePath::new("src/worker.rs")?,
        b"before: worker\n".as_slice(),
        b"after: worker\n".as_slice(),
    )];
    if mode == UndoFixtureMode::Conflict {
        files.push((
            long_path.clone(),
            b"before: release notes\n".as_slice(),
            b"after: release notes\n".as_slice(),
        ));
    }

    for (path, before, _) in &files {
        let full_path = root.join(path.as_str());
        fs::create_dir_all(
            full_path
                .parent()
                .ok_or("undo fixture path has no parent")?,
        )?;
        fs::write(&full_path, before)?;
        store.capture_project_mutation_before(root, project, run, seat, 1, path, fence)?;
    }

    let mut after_images = Vec::with_capacity(files.len());
    for (path, _, after) in &files {
        fs::write(root.join(path.as_str()), after)?;
        after_images.push(ProjectMutationAfterImage {
            path: path.clone(),
            after_hash: Some(ContentHash::sha256(after)),
        });
    }
    store.complete_project_mutation_snapshots(project, run, seat, 1, &after_images, fence)?;

    if mode == UndoFixtureMode::Conflict {
        fs::write(
            root.join(long_path.as_str()),
            b"changed by a person after the seat finished\n",
        )?;
    }
    Ok(())
}

fn capture_seed_todo_items(stress_fixture: bool) -> Vec<TodoItem> {
    if stress_fixture {
        (0..12)
            .map(|index| TodoItem {
                id: TodoItemId::new(),
                title: match index {
                    0 => "Define the terminal handoff contract".to_owned(),
                    1 => "Connect the terminal tab to the project PTY".to_owned(),
                    2 => "Verify input stays read-only before control".to_owned(),
                    3 => "Capture terminal reconnect behavior".to_owned(),
                    4 => "Test output retention after reconnect".to_owned(),
                    5 => "Review how the terminal behaves when a session reconnects after a long interruption and the previous output is only partially retained".to_owned(),
                    _ => format!("Verify terminal reconnect edge case {}", index + 1),
                },
                status: match index {
                    0 => TodoStatus::Completed,
                    1 => TodoStatus::InProgress,
                    _ => TodoStatus::Pending,
                },
                blocked_reason: (index == 1)
                    .then(|| "Waiting for the PTY session to reconnect".to_owned()),
            })
            .collect()
    } else {
        vec![
            TodoItem {
                id: TodoItemId::new(),
                title: "Define the terminal handoff contract".into(),
                status: TodoStatus::Completed,
                blocked_reason: None,
            },
            TodoItem {
                id: TodoItemId::new(),
                title: "Connect the terminal tab to the project PTY".into(),
                status: TodoStatus::InProgress,
                blocked_reason: Some("Waiting for the PTY session to reconnect".into()),
            },
            TodoItem {
                id: TodoItemId::new(),
                title: "Verify input stays read-only before control".into(),
                status: TodoStatus::Pending,
                blocked_reason: None,
            },
            TodoItem {
                id: TodoItemId::new(),
                title: "Capture terminal reconnect behavior".into(),
                status: TodoStatus::Pending,
                blocked_reason: None,
            },
        ]
    }
}

/// Builds a visibly labelled capture dataset using the same Runtime generation and Store
/// admission paths as an ordinary suggestion. The provider is an in-process deterministic fake.
async fn seed_proposals(
    runtime: &Runtime,
    project: ProjectId,
    route_source: SourceRevision,
    questions: &[(DecisionRequest, SeatId)],
) -> Result<(), Box<dyn std::error::Error>> {
    if questions.len() < 11 {
        return Err("proposal fixture needs eleven seeded questions".into());
    }
    let setup = Box::pin(prepare_proposal_fixture(runtime, project, questions)).await?;
    let proposals = Box::pin(create_fixture_proposals(
        runtime,
        project,
        &route_source,
        questions,
        &setup,
    ))
    .await?;
    finish_proposal_fixture(runtime, &proposals).await
}

struct ProposalFixtureSetup {
    model: hull_core::UserModelId,
    scope: ModelScope,
    source: ModelSource,
    seat: SeatId,
    task: TaskId,
    episodes: Vec<hull_core::EvidenceEpisodeId>,
    context: DecisionReadContext,
}

async fn prepare_proposal_fixture(
    runtime: &Runtime,
    project: ProjectId,
    questions: &[(DecisionRequest, SeatId)],
) -> Result<ProposalFixtureSetup, Box<dyn std::error::Error>> {
    let model_snapshot = runtime
        .get_or_create_default_user_model(ModelScope::Project(project))
        .await?;
    let model = model_snapshot.model;
    let scope = ModelScope::Project(project);

    for index in [1, 9, 10] {
        seed_answered_example(runtime, &questions[index].0).await?;
    }

    let snapshot = runtime.user_model_snapshot(model, scope.clone()).await?;
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            snapshot.state_revision,
            LearningControls::new(true, true),
        )
        .await?;
    let snapshot = runtime.user_model_snapshot(model, scope.clone()).await?;
    let source = ModelSource::new(
        ModelSourceId::new(),
        scope.clone(),
        SourceRevision::new(
            ProjectRelativePath::new("decision-journal.jsonl")?,
            ContentHash::sha256(b"explicit capture fixture journal source"),
        ),
        "decision-journal-v1".into(),
        SourcePermissions::new(true, true),
        SourceStatus::Active,
        Timestamp::now(),
    )?;
    ingest_fixture_answers(
        runtime,
        model,
        scope.clone(),
        source.clone(),
        model_snapshot.event_cursor,
        snapshot.state_revision,
    )
    .await?;
    let snapshot = runtime.user_model_snapshot(model, scope.clone()).await?;
    let seat = questions[0].1;
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Rebuild the user model (capture fixture)".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await?;
    let route = RouteId::from(CAPTURE_ROUTE);
    runtime
        .rewrite_user_model(RewriteUserModelInput {
            command_id: CommandId::new(),
            commit_command_id: CommandId::new(),
            revision_id: UserModelRevisionId::new(),
            committed_at: Timestamp::now(),
            model,
            scope: scope.clone(),
            expected_state: snapshot.state_revision,
            sources: vec![source.id()],
            task,
            run: RunId::new(),
            attempt: hull_core::AttemptId::new(),
            owner: seat,
            route: route.clone(),
            route_source: capture_route_source()?,
        })
        .await?;
    let evidence = runtime
        .user_model_evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .await?;
    let episodes = evidence
        .episodes
        .iter()
        .take(3)
        .map(hull_core::EvidenceEpisode::id)
        .collect::<Vec<_>>();
    if episodes.len() != 3 {
        return Err("capture fixture needs three evidence examples".into());
    }
    let context = DecisionReadContext::for_local_user(vec![project])?;
    Ok(ProposalFixtureSetup {
        model,
        scope,
        source,
        seat,
        task,
        episodes,
        context,
    })
}

async fn ingest_fixture_answers(
    runtime: &Runtime,
    model: hull_core::UserModelId,
    scope: ModelScope,
    source: ModelSource,
    mut after: hull_core::EventCursor,
    mut expected_state: hull_core::ModelStateRevision,
) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        let progress = runtime
            .ingest_user_behavior(
                CommandId::new(),
                model,
                scope.clone(),
                source.clone(),
                after,
                expected_state,
                100,
            )
            .await?;
        if progress.recorded == 0 {
            return Ok(());
        }
        after = progress.next_cursor;
        expected_state = progress.state_revision;
    }
}

async fn seed_answered_example(
    runtime: &Runtime,
    example: &DecisionRequest,
) -> Result<(), Box<dyn std::error::Error>> {
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: example.id,
                expected_revision: DecisionRevision::new(2)?,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: example.response_options[0].id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(example.response_options[0].label.clone()),
                },
                proposal: None,
                model_proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: None,
        }))
        .await?;
    Ok(())
}

async fn create_fixture_proposals(
    runtime: &Runtime,
    project: ProjectId,
    route_source: &SourceRevision,
    questions: &[(DecisionRequest, SeatId)],
    setup: &ProposalFixtureSetup,
) -> Result<Vec<(DecisionRequest, hull_core::UserModelProposal)>, Box<dyn std::error::Error>> {
    let ProposalFixtureSetup {
        model,
        scope,
        source,
        seat,
        task,
        episodes,
        context,
    } = setup;
    let task_ids = [task, task, task, task, task, task, task];
    let proposal_questions = [0_usize, 2, 3, 4, 5, 6, 8];
    let mut proposals = Vec::new();
    for (index, (question_index, task)) in proposal_questions.into_iter().zip(task_ids).enumerate()
    {
        let request = &questions[question_index].0;
        let current = runtime.user_model_snapshot(*model, scope.clone()).await?;
        let expires_at = Timestamp::from_utc(
            chrono::Utc::now()
                + chrono::Duration::milliseconds(if index == 2 { 900 } else { 30 * 60 * 1_000 }),
        );
        let key = ModelProposalReplayKey {
            proposal_id: UserModelProposalId::new(),
            proposal_command: CommandId::new(),
            generation_command: CommandId::new(),
            decision: request.id,
            project,
            request_revision: DecisionRevision::new(2)?,
            expected_proposal: None,
            model: *model,
            scope: scope.clone(),
            model_state: current.state_revision,
            model_revision: current
                .active_revision
                .as_ref()
                .ok_or("model revision missing")?
                .id(),
            evidence_cursor: current.evidence_cursor,
            source_set_revision: current.source_set_revision,
            sources: vec![source.id()],
            evidence: episodes.clone(),
            generation_run: RunId::new(),
            generation_attempt: hull_core::AttemptId::new(),
            route: CAPTURE_ROUTE.into(),
            route_source: route_source.clone(),
            created_at: Timestamp::now(),
            expires_at,
        };
        let receipt = Box::pin(
            runtime.generate_decision_proposal(GenerateDecisionProposalInput {
                context: context.clone(),
                replay_key: key,
                task: *task,
                owner: *seat,
            }),
        )
        .await?;
        proposals.push((request.clone(), receipt.proposal));
        if index == 0 {
            // A real control revision change leaves the suggestion visible but non-actionable.
            let state = runtime
                .user_model_snapshot(*model, scope.clone())
                .await?
                .state_revision;
            runtime
                .set_user_model_controls(
                    CommandId::new(),
                    *model,
                    scope.clone(),
                    state,
                    LearningControls::new(false, false),
                )
                .await?;
            let state = runtime
                .user_model_snapshot(*model, scope.clone())
                .await?
                .state_revision;
            runtime
                .set_user_model_controls(
                    CommandId::new(),
                    *model,
                    scope.clone(),
                    state,
                    LearningControls::new(true, true),
                )
                .await?;
        }
        if index == 2 {
            tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        }
    }
    Ok(proposals)
}

async fn finish_proposal_fixture(
    runtime: &Runtime,
    proposals: &[(DecisionRequest, hull_core::UserModelProposal)],
) -> Result<(), Box<dyn std::error::Error>> {
    let (accepted_request, accepted) = &proposals[4];
    let hull_core::ModelProposalContent::Suggested(suggestion) = &accepted.content else {
        return Err("capture fake did not produce the accepted suggestion".into());
    };
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: accepted_request.id,
                expected_revision: DecisionRevision::new(2)?,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: suggestion.option,
                payload: suggestion.payload.clone(),
                proposal: None,
                model_proposal: Some(accepted.pin()),
                note: None,
            },
            fence: None,
            continuation_wake: None,
        }))
        .await?;
    let (rejected_request, rejected) = &proposals[5];
    runtime
        .transition_decision_proposal(TransitionDecisionProposalInput {
            command_id: CommandId::new(),
            decision: rejected_request.id,
            expected_request_revision: DecisionRevision::new(2)?,
            expected_proposal: rejected.pin(),
            at: Timestamp::now(),
            transition: ProposalTerminalTransition::Reject,
        })
        .await?;
    Ok(())
}

/// Opens every entry in `QUESTIONS` from its seeded seat.
fn seed_questions(
    store: &Store,
    project: ProjectId,
    seat_ids: &[(&str, SeatId)],
    single_option_fixture: bool,
    approve_fixture: bool,
) -> Result<Vec<(DecisionRequest, SeatId)>, Box<dyn std::error::Error>> {
    let mut requests = Vec::new();
    for (asker, question, options) in QUESTIONS {
        let seat = seat_ids
            .iter()
            .find_map(|(name, id)| (name == asker).then_some(*id))
            .ok_or("question asker is not a seeded seat")?;
        let options = if single_option_fixture
            && *question == "How should we balance a reversible rollout with missing cost data?"
        {
            &options[..1]
        } else {
            options
        };
        requests.push((
            seed_question(
                store,
                project,
                seat,
                QuestionFixture {
                    asker,
                    question,
                    options,
                    question_kind: DecisionQuestionKind::Choose,
                    response_kind: DecisionResponseKind::Choose,
                    action: None,
                    evidence: &[],
                    review_links: &[],
                },
            )?,
            seat,
        ));
    }
    if approve_fixture {
        let (asker, seat) = seat_ids
            .iter()
            .find(|(name, _)| *name == "Reviewer")
            .copied()
            .ok_or("approval fixture needs a Reviewer seat")?;
        let path = ProjectRelativePath::new("src/worker.rs")?;
        let hash = ContentHash::sha256(b"capture-only exact action fixture");
        let action = PinnedAction {
            artifact: ArtifactRef {
                path: path.clone(),
                content_hash: hash.clone(),
                media_type: Some("text/plain".into()),
            },
            source_revision: SourceRevision::new(path, hash),
        };
        requests.push((
            seed_question(
                store,
                project,
                seat,
                QuestionFixture {
                    asker,
                    question: "Apply the edit to src/worker.rs?",
                    options: &["Apply this edit"],
                    question_kind: DecisionQuestionKind::ApproveAction,
                    response_kind: DecisionResponseKind::Approve,
                    action: Some(&action),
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
    question_kind: DecisionQuestionKind,
    response_kind: DecisionResponseKind,
    action: Option<&'a PinnedAction>,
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
            question_kind: DecisionQuestionKind::Choose,
            response_kind: DecisionResponseKind::Choose,
            action: None,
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
        question_kind,
        response_kind,
        action,
        evidence,
        review_links,
    } = fixture;
    let holder = format!("capture-seed-{asker}");
    let operation = store.begin_project_operation(project)?;
    let fence = store
        .acquire_owner(
            seat,
            &holder,
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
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
        question_kind,
        question: question.into(),
        response_options: options
            .iter()
            .map(|label| DecisionOption {
                id: DecisionOptionId::new(),
                response: response_kind,
                label: (*label).into(),
                constraints: Vec::new(),
                action: action.cloned(),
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
    store.release_owner(fence, &holder, &operation.as_ref())?;
    operation.complete_without_generation(store)?;
    Ok(request)
}
