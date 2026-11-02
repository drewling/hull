//! Seeds a fresh, isolated scratch Store with valid project-scoped user-model records.
//!
//! Capture-only command:
//! `cargo run -p hull-runtime --example user_model_capture_seed -- "$HOME/.jcode/scratch/hull-user-model-capture"`
//! Add `--many` for a 30-belief scroll fixture, `--many-evidence` for a page of 100+ episodes,
//! or `--empty` for the first-run, learning-off state.
//! Then launch Hull with `--data-dir` set to that same path. The directory must be fresh and under
//! `$HOME/.jcode/scratch` (or `$JCODE_SCRATCH_DIR`). All records are committed through Store and
//! Runtime APIs, and the project name explicitly labels the sample as capture-only.

use hull_core::{
    Actor, AnswerOrigin, AttemptId, AttemptRouteSnapshot, AttemptState, BeliefUncertainty,
    BlockedWorkContext, CommandId, ConditionalBelief, ConditionalBeliefInput, ContentHash,
    DecisionAnswer, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionState, DecisionUrgency, DecisionValue, DomainEvent, EventCursor, EvidenceEpisode,
    EvidenceEpisodeId, EvidenceEpisodeInput, EvidenceTrust, LearningControls, ModelDimension,
    ModelRevision, ModelScope, ModelSource, ModelSourceId, ProjectId, ProjectRelativePath,
    QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourcePermissions, SourceRevision,
    SourceStatus, Timestamp, UserModelRevision, UserModelRevisionId, UserModelRevisionInput,
};
use hull_runtime::{ImportAdoptionSelection, Runtime, ShutdownMode};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, RecordEvidenceInput,
    ReplaceUserModelInput, Store,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(root) = args.next().map(PathBuf::from) else {
        eprintln!("usage: user_model_capture_seed <fresh-scratch-dir> [--many | --empty]");
        return ExitCode::from(2);
    };
    let mut many = false;
    let mut many_evidence = false;
    let mut empty = false;
    for arg in args {
        match arg.to_str() {
            Some("--many") if !many && !empty => many = true,
            Some("--many-evidence") if !many_evidence && !empty => many_evidence = true,
            Some("--empty") if !many && !many_evidence && !empty => empty = true,
            _ => {
                eprintln!(
                    "usage: user_model_capture_seed <fresh-scratch-dir> [--many] [--many-evidence] | [--empty]"
                );
                return ExitCode::from(2);
            }
        }
    }
    if let Err(error) = validate_scratch_target(&root) {
        eprintln!("user_model_capture_seed: {error}");
        return ExitCode::from(2);
    }
    if let Err(error) = fs::create_dir_all(&root) {
        eprintln!("user_model_capture_seed: {error}");
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("user_model_capture_seed: could not start Runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(seed(&root, many, many_evidence, empty)) {
        Ok(()) => {
            println!("Seeded capture-only user-model data at {}", root.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("user_model_capture_seed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn validate_scratch_target(root: &Path) -> Result<(), String> {
    let base = std::env::var_os("JCODE_SCRATCH_DIR").map_or_else(
        || {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".jcode/scratch")
        },
        PathBuf::from,
    );
    fs::create_dir_all(&base)
        .map_err(|error| format!("could not prepare scratch root: {error}"))?;
    let base = base
        .canonicalize()
        .map_err(|error| format!("could not resolve scratch root: {error}"))?;
    let parent = root
        .parent()
        .ok_or_else(|| "target needs a parent directory".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not prepare target parent: {error}"))?;
    let parent = parent
        .canonicalize()
        .map_err(|error| format!("could not resolve target parent: {error}"))?;
    if !parent.starts_with(&base) {
        return Err(format!("target must be under {}", base.display()));
    }
    if root.exists() {
        let metadata = fs::symlink_metadata(root).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("target must be a new, ordinary directory".to_owned());
        }
        if fs::read_dir(root)
            .map_err(|error| error.to_string())?
            .next()
            .is_some()
        {
            return Err("target directory is not empty; no files were changed".to_owned());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn seed(
    root: &Path,
    many: bool,
    many_evidence: bool,
    empty: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let project = ProjectId::new();
    fs::write(root.join("project-id"), project.as_uuid().to_string())?;
    let scope = ModelScope::Project(project);
    let store = Store::open(root.join("hull.sqlite"))?;
    store.create_project_with_root(
        CommandId::new(),
        project,
        "Sample user model · capture only",
        root,
    )?;
    let runtime = Runtime::new(store.clone(), root.join("artifacts"), vec![], vec![])?;
    let model = runtime
        .get_or_create_default_user_model(scope.clone())
        .await?
        .model;
    let snapshot = runtime.user_model_snapshot(model, scope.clone()).await?;
    runtime
        .set_user_model_controls(
            CommandId::new(),
            model,
            scope.clone(),
            snapshot.state_revision,
            LearningControls::new(!empty, !empty),
        )
        .await?;
    if empty {
        runtime.shutdown(ShutdownMode::Drain).await?;
        return Ok(());
    }

    let worker = SeatId::new();
    store.create_seat(
        CommandId::new(),
        project,
        worker,
        "Capture sample",
        "capture-only",
    )?;
    let fence = runtime
        .acquire_owner(
            project,
            worker,
            "user-model-capture-seed".to_owned(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await?
        .fence;
    seed_answer(
        &store,
        project,
        worker,
        fence,
        "When reviewing work, what matters most?",
        "Ship a working slice before polishing docs.",
        "Small, complete changes are easier to review.",
    )?;
    seed_answer(
        &store,
        project,
        worker,
        fence,
        "When a deadline conflicts with documentation, what should happen?",
        "Ship the working slice first, then write the guide.",
        "Delivery comes before polish.",
    )?;
    seed_answer(
        &store,
        project,
        worker,
        fence,
        "How should uncertain changes be handled?",
        "Show real data over placeholders.",
        "Unknown values should remain visible as unknown.",
    )?;
    if many_evidence {
        for index in 0..105 {
            let question = format!("Capture-only evidence example {index:03}");
            seed_answer(
                &store,
                project,
                worker,
                fence,
                &question,
                "Keep the user-visible outcome clear.",
                "Illustrative capture-only answer.",
            )?;
        }
    }

    let source_id = ModelSourceId::new();
    let source_path = root.join("capture-only/seeded-answers.md");
    fs::create_dir_all(
        source_path
            .parent()
            .ok_or("seeded answer source has no parent")?,
    )?;
    let source_bytes = b"Illustrative answers generated by the capture-only seed command.\n";
    fs::write(&source_path, source_bytes)?;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("capture-only/seeded-answers.md")?,
        ContentHash::sha256(source_bytes),
    );
    let source = ModelSource::new(
        source_id,
        scope.clone(),
        source_revision.clone(),
        "capture-seed-v1".to_owned(),
        SourcePermissions::new(true, true),
        SourceStatus::Active,
        Timestamp::now(),
    )?;
    let mut state = runtime
        .user_model_snapshot(model, scope.clone())
        .await?
        .state_revision;
    let mut cursor = EventCursor::new(0);
    let mut episodes = Vec::new();
    let mut evidence_has_next_page = false;
    loop {
        let progress = runtime
            .ingest_user_behavior(
                CommandId::new(),
                model,
                scope.clone(),
                source.clone(),
                cursor,
                state,
                100,
            )
            .await?;
        cursor = progress.next_cursor;
        state = progress.state_revision;
        if progress.recorded == 0 {
            break;
        }
        let page = runtime
            .user_model_evidence_page(model, scope.clone(), None, 100, 1024 * 1024)
            .await?;
        evidence_has_next_page = page.next.is_some();
        episodes = page.episodes;
    }
    let minimum_episodes = if many_evidence { 100 } else { 3 };
    if episodes.len() < minimum_episodes {
        return Err(format!(
            "expected at least {minimum_episodes} recorded manual choices, found {}",
            episodes.len()
        )
        .into());
    }
    if many_evidence && !evidence_has_next_page {
        return Err("expected a continuation page beyond the first 100 evidence episodes".into());
    }

    let import_path = root.join("capture-only/imported-decisions.jsonl");
    fs::create_dir_all(import_path.parent().ok_or("import path has no parent")?)?;
    fs::write(
        &import_path,
        "{\"schema_version\":1,\"decision_id\":\"capture-import-1\",\"situation\":\"How should work be presented to a new reviewer?\",\"options\":[\"Full log\",\"Short summary with source links\"],\"selection_or_correction\":\"Short summary with source links\",\"rationale\":\"Imported from the capture-only example file.\"}\n",
    )?;
    let preview = runtime
        .preview_user_model_import(vec![import_path.clone()])
        .await?;
    let before_import = runtime.user_model_snapshot(model, scope.clone()).await?;
    runtime
        .adopt_user_model_import(
            CommandId::new(),
            model,
            scope.clone(),
            before_import.state_revision,
            vec![import_path],
            preview,
            vec![ImportAdoptionSelection::new(
                0,
                vec!["capture-import-1".to_owned()],
                SourcePermissions::new(true, true),
            )],
        )
        .await?;

    let (run, attempt, run_fence) = seed_completed_generation(&store, project, worker, fence)?;
    let completed = store.events_after(project, EventCursor::new(0), 1000)?;
    let inference_origin = completed.events.into_iter().find_map(|event| {
        matches!(event.event, DomainEvent::AttemptTransitioned { run: event_run, attempt: event_attempt, state: AttemptState::Completed }
            if event_run == run && event_attempt == attempt).then_some(event.id)
    }).ok_or("completed attempt event was not recorded")?;
    let inferred = EvidenceEpisode::new(EvidenceEpisodeInput {
        id: EvidenceEpisodeId::new(),
        source: source.id(),
        source_revision,
        origin_event: Some(inference_origin),
        dedup_key: "capture-inference".to_owned(),
        scope: scope.clone(),
        actor: Actor::Seat(worker),
        trust: EvidenceTrust::AgentInference,
        situation: "Across several completed reviews".to_owned(),
        options: vec![
            "A detailed report".to_owned(),
            "A concise summary".to_owned(),
        ],
        selection_or_correction: "A concise summary with evidence links".to_owned(),
        rationale: Some("Repeatedly chose the shorter review format.".to_owned()),
        supersedes: None,
        occurred_at: Some(Timestamp::now()),
        recorded_at: Timestamp::now(),
    })?;
    let before_inference = runtime.user_model_snapshot(model, scope.clone()).await?;
    store.record_evidence(RecordEvidenceInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(worker),
        fence: Some(run_fence),
        model,
        scope: scope.clone(),
        expected_state: before_inference.state_revision,
        source: source.clone(),
        episode: inferred,
    })?;
    episodes = runtime
        .user_model_evidence_page(model, scope.clone(), None, 100, 1024 * 1024)
        .await?
        .episodes;
    let evidence_ids = episodes.iter().map(EvidenceEpisode::id).collect::<Vec<_>>();
    let current = runtime.user_model_snapshot(model, scope.clone()).await?;
    let dimensions = [
        ModelDimension::Priorities,
        ModelDimension::Tradeoffs,
        ModelDimension::Risk,
        ModelDimension::Taste,
    ];
    let belief_count = if many { 30 } else { 6 };
    let mut beliefs = Vec::with_capacity(belief_count);
    for index in 0..belief_count {
        let dimension = dimensions[index % dimensions.len()];
        let text = if index == 0 && many {
            "Ship a working slice before polishing docs, while preserving clear evidence, explicit tradeoffs, and a concise explanation for anyone who inherits the work. This intentionally long capture example checks how a real belief wraps and truncates in the list.".to_owned()
        } else if index == 0 {
            "Ship a working slice before polishing docs.".to_owned()
        } else {
            belief_text(dimension, index / dimensions.len()).to_owned()
        };
        beliefs.push(ConditionalBelief::new(ConditionalBeliefInput {
            dimension,
            condition: if index == 0 {
                "When a deadline and documentation request conflict".to_owned()
            } else {
                belief_condition(dimension, index / dimensions.len()).to_owned()
            },
            belief: text,
            supporting: if index == 0 {
                evidence_ids.iter().take(32).copied().collect()
            } else {
                evidence_ids.iter().take(3).copied().collect()
            },
            counterexamples: if index == 1 {
                evidence_ids.get(3).copied().into_iter().collect()
            } else {
                Vec::new()
            },
            uncertainty: if index % 4 == 0 {
                BeliefUncertainty::Tentative
            } else {
                BeliefUncertainty::Supported
            },
        })?);
    }
    let revision = UserModelRevision::new(UserModelRevisionInput {
        model,
        id: UserModelRevisionId::new(),
        revision: ModelRevision::new(1)?,
        previous: None,
        scope: scope.clone(),
        expected_state: current.state_revision,
        evidence_cursor: current.evidence_cursor,
        policy_revision: 1,
        beliefs,
        insufficient_dimensions: vec![ModelDimension::Communication],
        generation_run: run,
        generation_attempt: attempt,
        schema_version: 1,
        counting_revision: 1,
        committed_at: Timestamp::now(),
    })?;
    store.replace_user_model(ReplaceUserModelInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(worker),
        fence: Some(run_fence),
        revision,
    })?;
    seed_answer(
        &store,
        project,
        worker,
        run_fence,
        "When a review is blocked by uncertainty, what should Hull do?",
        "Show the uncertainty and ask before making the assumption.",
        "A visible question is safer than a confident guess.",
    )?;
    let current = runtime.user_model_snapshot(model, scope.clone()).await?;
    let _ = runtime
        .ingest_user_behavior(
            CommandId::new(),
            model,
            scope.clone(),
            source,
            cursor,
            current.state_revision,
            100,
        )
        .await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

fn belief_text(dimension: ModelDimension, ordinal: usize) -> &'static str {
    match (dimension, ordinal) {
        (ModelDimension::Priorities, 0) => "Finish the working slice before optional polish.",
        (ModelDimension::Priorities, 1) => "Keep the next step visible when handing work off.",
        (ModelDimension::Priorities, 2) => {
            "Resolve the highest-impact blocker before adding scope."
        }
        (ModelDimension::Priorities, 3) => {
            "Keep review changes small and independently verifiable."
        }
        (ModelDimension::Priorities, 4) => "Surface the decision that needs an owner.",
        (ModelDimension::Priorities, 5) => "Preserve a runnable path while splitting work.",
        (ModelDimension::Priorities, 6) => "Close one acceptance gap before starting another.",
        (ModelDimension::Priorities, _) => "Keep handoff evidence close to the change.",
        (ModelDimension::Tradeoffs, 0) => "Prefer an explicit tradeoff over a hidden compromise.",
        (ModelDimension::Tradeoffs, 1) => "Choose reversible steps when evidence is incomplete.",
        (ModelDimension::Tradeoffs, 2) => "Compare the cost of delay with the cost of rework.",
        (ModelDimension::Tradeoffs, 3) => "Choose a smaller release when scope threatens delivery.",
        (ModelDimension::Tradeoffs, 4) => "Spend review time where failures would be costly.",
        (ModelDimension::Tradeoffs, 5) => "Prefer a clear limitation over a hidden workaround.",
        (ModelDimension::Tradeoffs, 6) => "Keep dependencies narrow when changing a contract.",
        (ModelDimension::Tradeoffs, _) => "Balance fast feedback with a useful acceptance check.",
        (ModelDimension::Risk, 0) => "Keep uncertain values visible rather than inventing data.",
        (ModelDimension::Risk, 1) => "Ask before an action that could discard user work.",
        (ModelDimension::Risk, 2) => "Keep a recovery path for changes with broad effects.",
        (ModelDimension::Risk, 3) => "Verify the exact target before a destructive action.",
        (ModelDimension::Risk, 4) => "Preserve evidence when a result may be hard to reproduce.",
        (ModelDimension::Risk, 5) => "Bound retries when a service is unavailable.",
        (ModelDimension::Risk, 6) => "Keep private data out of logs and screenshots.",
        (ModelDimension::Risk, _) => "Confirm ownership before changing shared state.",
        (ModelDimension::Taste, 0) => "Use concise summaries with links to supporting evidence.",
        (ModelDimension::Taste, 1) => "Keep interfaces calm, legible and easy to scan.",
        (ModelDimension::Taste, 2) => "Use clear labels instead of unexplained icons.",
        (ModelDimension::Taste, 3) => "Keep related controls close to the content they affect.",
        (ModelDimension::Taste, 4) => "Use examples that resemble real project data.",
        (ModelDimension::Taste, 5) => "Keep error messages direct and actionable.",
        (ModelDimension::Taste, 6) => "Make the next step visible in empty states.",
        (ModelDimension::Taste, _) => "Use consistent words for the same action.",
        (ModelDimension::Communication, _) => "",
    }
}

fn belief_condition(dimension: ModelDimension, ordinal: usize) -> &'static str {
    match (dimension, ordinal) {
        (ModelDimension::Priorities, 1) => "When handing work to another seat",
        (ModelDimension::Priorities, 2) => "When several blockers compete for attention",
        (ModelDimension::Priorities, 3) => "When a change is ready for review",
        (ModelDimension::Priorities, 4) => "When an unresolved choice needs an owner",
        (ModelDimension::Priorities, 5) => "When a task needs to be split",
        (ModelDimension::Priorities, 6) => "When acceptance still has open gaps",
        (ModelDimension::Priorities, _) => "When passing work to someone new",
        (ModelDimension::Tradeoffs, 0) => "When a decision has competing costs",
        (ModelDimension::Tradeoffs, 1) => "When evidence is incomplete",
        (ModelDimension::Tradeoffs, 2) => "When delivery may slip",
        (ModelDimension::Tradeoffs, 3) => "When optional scope threatens the deadline",
        (ModelDimension::Tradeoffs, 4) => "When review capacity is limited",
        (ModelDimension::Tradeoffs, 5) => "When a shortcut hides a limitation",
        (ModelDimension::Tradeoffs, 6) => "When a shared contract is changing",
        (ModelDimension::Tradeoffs, _) => "When deciding how much to verify",
        (ModelDimension::Risk, 0) => "When a value is unknown",
        (ModelDimension::Risk, 1) => "When an action could remove data",
        (ModelDimension::Risk, 2) => "When a change affects multiple users",
        (ModelDimension::Risk, 3) => "Before an irreversible operation",
        (ModelDimension::Risk, 4) => "When a result is difficult to reproduce",
        (ModelDimension::Risk, 5) => "When a dependency is temporarily unavailable",
        (ModelDimension::Risk, 6) => "When preparing a shareable capture",
        (ModelDimension::Risk, _) => "When changing shared project state",
        (ModelDimension::Taste, 0) => "When reporting a decision",
        (ModelDimension::Taste, 1) => "When choosing a layout",
        (ModelDimension::Taste, 2) => "When labeling an unfamiliar action",
        (ModelDimension::Taste, 3) => "When designing related controls",
        (ModelDimension::Taste, 4) => "When building a sample screen",
        (ModelDimension::Taste, 5) => "When something fails",
        (ModelDimension::Taste, 6) => "When the user has nothing to review",
        (ModelDimension::Taste, _) => "When naming an action",
        (ModelDimension::Communication, _) => "",
    }
}

fn seed_answer(
    store: &Store,
    project: ProjectId,
    requester: SeatId,
    fence: hull_core::OwnerFence,
    question: &str,
    answer_text: &str,
    note: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let now = Timestamp::now();
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None)?,
        created_at: now,
        origin: DecisionOrigin {
            task: None,
            obligation: None,
            requester,
            requester_generation: fence.generation,
        },
        route: vec![
            hull_core::DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            hull_core::DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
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
        question_kind: hull_core::DecisionQuestionKind::Choose,
        question: question.to_owned(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: answer_text.to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    };
    store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(requester),
        fence,
        request,
    })?;
    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(requester),
        fence: Some(fence),
        user_override_reason: None,
    })?;
    store.answer_decision(AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::new(2)?,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text(answer_text.to_owned()),
            },
            proposal: None,
            model_proposal: None,
            note: Some(note.to_owned()),
        },
        fence: None,
        continuation_wake: None,
    })?;
    Ok(())
}

fn seed_completed_generation(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    fence: hull_core::OwnerFence,
) -> Result<(RunId, AttemptId, hull_core::OwnerFence), Box<dyn std::error::Error>> {
    let task = hull_core::TaskId::new();
    store.create_task(
        CommandId::new(),
        project,
        task,
        "Rebuild the user model",
        QueueItemId::new(),
        seat,
    )?;
    let run = RunId::new();
    let operation = store.begin_project_operation(project)?;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("capture-only/model-instructions.md")?,
        ContentHash::sha256(b"Capture-only model generation provenance."),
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
    let attempt = AttemptId::new();
    operation.bind_generation(run, attempt)?;
    store.start_attempt(
        CommandId::new(),
        run,
        attempt,
        AttemptRouteSnapshot {
            provider: "capture-only".to_owned(),
            route: "local-capture-seed".to_owned(),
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
    Ok((run, attempt, fence))
}
