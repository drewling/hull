use hull_core::{
    Actor, AttemptId, AttemptRouteSnapshot, BlockedWorkContext, CommandId, ContentHash,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, EventCursor, ProjectId, QueueItemId,
    RunContext, RunId, RunStopReason, Scope, SeatId, SourceRevision, TaskId, Timestamp,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::{StopRunWithDecisionInput, Store};
use std::path::Path;

const PROVIDER: &str = "capture-only-fake";
const ROUTE: &str = "capture-proposal-route";
const ROUTE_CONFIG: &[u8] = br#"{
  "default_route": "capture-proposal-route",
  "routes": [
    {
      "id": "capture-proposal-route",
      "provider_id": "capture-only-fake",
      "provider": "openai",
      "endpoint": "http://127.0.0.1:18765/v1",
      "model": "capture-fixture",
      "auth": "api_key",
      "max_output_tokens": 64,
      "stream_idle_timeout_seconds": 60
    }
  ]
}
"#;
const ROUTE_CONFIG_SHA256: &str =
    "8b4ba8aa96e22e466fdef3d885e0e56d58bc2a054932f6c18da53e79bf99c087";
const SEED_SOURCE: &str = "capture_seed::loop_stop_retry";

struct SeededStop {
    decision: DecisionId,
    run: RunId,
    attempt: AttemptId,
    route_source: SourceRevision,
    stop_command: CommandId,
    decision_created_cursor: EventCursor,
}

pub(super) async fn seed(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    std::fs::create_dir(root)?;
    std::fs::write(root.join("provider-routes.json"), ROUTE_CONFIG)?;
    let host_routes = hull_runtime::load_host_provider_routes(root)?;
    let route_source = host_routes
        .route_source
        .clone()
        .ok_or("host route loader omitted its source revision")?;
    if ROUTE_CONFIG.len() != 364 || route_source.content_hash.to_string() != ROUTE_CONFIG_SHA256 {
        return Err("host route loader returned an unexpected source revision".into());
    }

    let project = ProjectId::new();
    std::fs::write(root.join("project-id"), project.as_uuid().to_string())?;

    let store = Store::open(root.join("hull.sqlite"))?;
    let runtime = Runtime::new(
        store.clone(),
        root.join("artifacts"),
        host_routes.routes,
        host_routes.providers,
    )?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Hull Retry Proof".into(),
            root: Some(root.to_path_buf()),
        })
        .await?;

    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Retry fixture".into(),
            role: "implementer".into(),
        })
        .await?;
    let task = TaskId::new();
    store.create_task(
        CommandId::new(),
        project,
        task,
        "Exercise stopped-run Retry",
        QueueItemId::new(),
        seat,
    )?;

    let seeded = seed_stopped_run(&store, project, task, seat, route_source)?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);
    drop(store);

    let reopened_store = Store::open(root.join("hull.sqlite"))?;
    let link = reopened_store
        .interrupted_run_for_decision(project, seeded.decision)?
        .ok_or("reopened Store did not resolve the seeded stopped run")?;
    if link.decision != seeded.decision
        || link.run != seeded.run
        || link.attempt != seeded.attempt
        || link.reason != RunStopReason::LoopDetected
        || link.command_id != seeded.stop_command
        || link.decision_created_cursor != seeded.decision_created_cursor
    {
        return Err("reopened Store resolved to an unexpected decision/run/attempt link".into());
    }
    let retry_snapshot =
        reopened_store.generation_retry_snapshot(project, seeded.run, seeded.attempt)?;
    let persisted_attempt = retry_snapshot
        .requested_attempt
        .ok_or("reopened Store omitted the seeded attempt")?;
    if persisted_attempt.route.source_revision != seeded.route_source
        || persisted_attempt.route.provider != PROVIDER
        || persisted_attempt.route.route != ROUTE
        || persisted_attempt.route.model != "capture-fixture"
    {
        return Err("reopened attempt route does not match the loaded host route source".into());
    }
    let persisted_route_config = std::fs::read(root.join("provider-routes.json"))?;
    if ContentHash::sha256(&persisted_route_config) != seeded.route_source.content_hash {
        return Err("provider route config changed after the attempt source was pinned".into());
    }
    drop(reopened_store);

    let seed_source_hash = ContentHash::sha256(include_bytes!("loop_stop_retry.rs"));
    Ok(format!(
        "seeded stopped-run Retry fixture\nroot={}\nproject={project}\ndecision={}\nrun={}\nattempt={}\nstop_reason={:?}\ndecision_created_cursor={}\nprovider={PROVIDER}\nroute={ROUTE}\nseed_source={SEED_SOURCE}\nseed_source_sha256={seed_source_hash}\nroute_source={}\nroute_source_sha256={}",
        root.display(),
        seeded.decision,
        seeded.run,
        seeded.attempt,
        link.reason,
        seeded.decision_created_cursor.get(),
        persisted_attempt.route.source_revision.path,
        persisted_attempt.route.source_revision.content_hash,
    ))
}

fn seed_stopped_run(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    route_source: SourceRevision,
) -> Result<SeededStop, Box<dyn std::error::Error>> {
    let operation = store.begin_project_operation(project)?;
    let holder = "capture-seed-loop-stop-retry";
    let fence = store
        .acquire_owner(
            seat,
            holder,
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )?
        .fence;
    let run = RunId::new();
    let attempt = AttemptId::new();
    let decision_id = DecisionId::new();
    let scope = Scope::new(project, None, None)?;
    let context = RunContext::new(run, task, scope, fence, vec![route_source.clone()]);

    store.begin_run(CommandId::new(), context, &operation.as_ref())?;
    store.start_attempt(
        CommandId::new(),
        run,
        attempt,
        AttemptRouteSnapshot {
            provider: PROVIDER.into(),
            route: ROUTE.into(),
            model: "capture-fixture".into(),
            source_revision: route_source.clone(),
            credential_ref: None,
        },
        fence,
        &operation.as_ref(),
    )?;
    operation.bind_generation(run, attempt)?;

    let decision = stopped_decision(decision_id, scope, seat, fence);
    let stop_command = CommandId::new();
    let receipt = store.stop_run_with_decision(
        StopRunWithDecisionInput {
            command_id: stop_command,
            run,
            attempt,
            reason: RunStopReason::LoopDetected,
            fence,
            decision,
        },
        &operation.as_ref(),
    )?;
    let decision_created_cursor = receipt
        .last_cursor
        .ok_or("stop receipt omitted its decision cursor")?;
    store.release_owner(fence, holder, &operation.as_ref())?;
    operation.complete_generation(store)?;

    Ok(SeededStop {
        decision: decision_id,
        run,
        attempt,
        route_source,
        stop_command,
        decision_created_cursor,
    })
}

fn stopped_decision(
    decision_id: DecisionId,
    scope: Scope,
    seat: SeatId,
    fence: hull_core::OwnerFence,
) -> DecisionRequest {
    let created_at = Timestamp::now();
    DecisionRequest {
        id: decision_id,
        revision: DecisionRevision::FIRST,
        scope,
        created_at,
        origin: DecisionOrigin {
            task: None,
            obligation: None,
            requester: seat,
            requester_generation: fence.generation,
        },
        route: vec![DecisionRouteHop {
            holder: Actor::User,
            entered_at: created_at,
            state: DecisionHopState::Current,
        }],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Urgent,
        blocked: BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "This capture fixture stopped a run so the local Retry flow can be inspected. No provider request was made while seeding.".into(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "I reviewed this stop".into(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}
