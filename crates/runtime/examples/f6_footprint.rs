//! Runtime-only footprint baseline using the public Runtime and `SQLite` Store.
//!
//! Run with `cargo run -p hull-runtime --example f6_footprint -- --measure`.
//! Acceptance mode splits active Runtime-facade scaling from the production CLI idle lifecycle.
//! It does not measure the desktop UI or launcher and never calls an external provider.

#[path = "f6_footprint/production.rs"]
mod production;

use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::lifecycle::{IdleDecision, IdlePolicy};
use hull_runtime::{
    McpServerRegistration, ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode,
};
use hull_store::Store;
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const WINDOW: Duration = Duration::from_secs(20);
const PROVIDER_HOLD: Duration = Duration::from_secs(27);
const DEFAULT_SAMPLES: usize = 3;
const LIMIT: usize = 10_000;
const ROSTER_LIMIT: usize = 500;
const ROUTE_NAME: &str = "f6-fixture-route";

struct FixtureProvider {
    started: Arc<AtomicUsize>,
}

impl Provider for FixtureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        Box::pin(async move {
            started.fetch_add(1, Ordering::SeqCst);
            let completion = stream::once(async move {
                tokio::select! {
                    () = tokio::time::sleep(PROVIDER_HOLD) => Ok(ProviderEvent::Completed),
                    () = cancellation.cancelled() => Err(ProviderError::Cancelled),
                }
            });
            let events = stream::iter([Ok(ProviderEvent::TextDelta("fixture output".into()))])
                .chain(completion);
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

struct McpFixtureProvider {
    calls: AtomicUsize,
    gate: Arc<McpProviderGate>,
}

struct McpProviderGate {
    active: AtomicUsize,
    held: watch::Sender<bool>,
}

impl McpProviderGate {
    fn set_held(&self, held: bool) {
        self.held.send_replace(held);
    }
}

impl Provider for McpFixtureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let has_tool_result = request.messages().iter().any(|message| {
            message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolResult(_)))
        });
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.clone();
        let mut held = gate.held.subscribe();
        Box::pin(async move {
            if has_tool_result {
                gate.active.fetch_add(1, Ordering::SeqCst);
                while *held.borrow() {
                    held.changed().await.map_err(|_| ProviderError::Transient)?;
                }
                gate.active.fetch_sub(1, Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            let events = if has_tool_result {
                vec![
                    Ok(ProviderEvent::TextDelta("local MCP result observed".into())),
                    Ok(ProviderEvent::Completed),
                ]
            } else {
                let native_id = ProviderCallId::new(format!("f6-mcp-call-{call_number}"))
                    .map_err(|_| ProviderError::Transient)?;
                let arguments = serde_json::json!({"text": "fixture MCP call"});
                vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: native_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments)
                            .map_err(|_| ProviderError::Transient)?,
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id: native_id,
                        name: "echo".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ]
            };
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

struct ProcessSample {
    rss_start_kib: u64,
    rss_end_kib: u64,
    process_tree_rss_start_kib: u64,
    process_tree_rss_end_kib: u64,
    child_rss_start_kib: u64,
    child_rss_end_kib: u64,
    process_count_start: usize,
    process_count_end: usize,
    pids_start: String,
    pids_end: String,
    fd_count_start: DescriptorSnapshot,
    fd_count_end: DescriptorSnapshot,
    cpu_percent: f64,
    elapsed_seconds: f64,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    hull_runtime::diagnostics::init();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let samples = sample_count(&args)?;
    if args.iter().any(|arg| arg == "--plan") {
        println!("seat_count,state,sample,path,window_seconds");
        for sample in 1..=samples {
            println!(
                "0,reference,{sample},runtime-reference,{}",
                WINDOW.as_secs()
            );
        }
        for seats in [1, 5, 20] {
            for state in ["idle", "active"] {
                for sample in 1..=samples {
                    let path = if state == "idle" {
                        "production-cli-idle"
                    } else {
                        "runtime-facade-active+mcp"
                    };
                    println!("{seats},{state},{sample},{path},{}", WINDOW.as_secs());
                }
            }
        }
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--smoke") {
        for state in ["idle", "active"] {
            for sample in 1..=samples {
                let observation = Box::pin(measure_preliminary_cell(1, state, sample)).await?;
                println!(
                    "smoke,1,{state},{sample},path={},proof={},startup_ms={:.3},rss_start_kib={},rss_end_kib={},cpu_percent={:.3},tree_rss_start_kib={},tree_rss_end_kib={},child_rss_start_kib={},child_rss_end_kib={},process_count_start={},process_count_end={},pids_start={},pids_end={},fd_count_start={},fd_count_end={}",
                    observation.path,
                    observation.proof,
                    observation.startup_ms,
                    observation.process.rss_start_kib,
                    observation.process.rss_end_kib,
                    observation.process.cpu_percent,
                    observation.process.process_tree_rss_start_kib,
                    observation.process.process_tree_rss_end_kib,
                    observation.process.child_rss_start_kib,
                    observation.process.child_rss_end_kib,
                    observation.process.process_count_start,
                    observation.process.process_count_end,
                    observation.process.pids_start,
                    observation.process.pids_end,
                    observation.process.fd_count_start.display(),
                    observation.process.fd_count_end.display(),
                );
            }
        }
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--mcp-cycle") {
        run_mcp_cycle().await?;
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--production-probe") {
        let hull_bin = option_path(&args, "--hull-bin")?;
        let idle_after_seconds = option_u64(&args, "--idle-after-seconds")?;
        if idle_after_seconds == 0 {
            return Err("--idle-after-seconds must be greater than zero".into());
        }
        println!("PROBE_ONLY=true; one seat per path; not acceptance evidence");
        for state in ["active", "idle"] {
            let observation = if state == "active" {
                production::measure_active_cell(1, 1).await?
            } else {
                production::measure_cli_idle_cell(&hull_bin, 1, 1, idle_after_seconds).await?
            };
            println!(
                "state={state};path={};proof={};startup_ms={:.3};coordinator_rss_kib={}..{};tree_rss_kib={}..{};fds={}..{}",
                observation.path,
                observation.proof,
                observation.startup_ms,
                observation.process.rss_start_kib,
                observation.process.rss_end_kib,
                observation.process.process_tree_rss_start_kib,
                observation.process.process_tree_rss_end_kib,
                observation.process.fd_count_start.display(),
                observation.process.fd_count_end.display(),
            );
        }
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--active-matrix") {
        if samples < 5 {
            return Err("--active-matrix requires at least five samples".into());
        }
        println!(
            "# Active Runtime-facade path only; idle CLI lifecycle remains separately blocked."
        );
        println!(
            "seat_count,state,sample,path,proof,startup_ms,coordinator_rss_start_kib,coordinator_rss_end_kib,cpu_percent,window_seconds,tree_rss_start_kib,tree_rss_end_kib,child_rss_start_kib,child_rss_end_kib,process_count_start,process_count_end,pids_start,pids_end,fd_count_start,fd_count_end"
        );
        for seats in [0, 1, 5, 20] {
            for sample in 1..=samples {
                let observation = production::measure_active_cell(seats, sample).await?;
                println!(
                    "{seats},active,{sample},{path},{proof},{startup:.3},{rss_start},{rss_end},{cpu:.3},{window:.3},{tree_start},{tree_end},{child_start},{child_end},{count_start},{count_end},{pids_start},{pids_end},{fd_start},{fd_end}",
                    path = observation.path,
                    proof = observation.proof,
                    startup = observation.startup_ms,
                    rss_start = observation.process.rss_start_kib,
                    rss_end = observation.process.rss_end_kib,
                    cpu = observation.process.cpu_percent,
                    window = observation.process.elapsed_seconds,
                    tree_start = observation.process.process_tree_rss_start_kib,
                    tree_end = observation.process.process_tree_rss_end_kib,
                    child_start = observation.process.child_rss_start_kib,
                    child_end = observation.process.child_rss_end_kib,
                    count_start = observation.process.process_count_start,
                    count_end = observation.process.process_count_end,
                    pids_start = observation.process.pids_start,
                    pids_end = observation.process.pids_end,
                    fd_start = observation.process.fd_count_start.display(),
                    fd_end = observation.process.fd_count_end.display(),
                );
            }
        }
        return Ok(());
    }
    if !args.iter().any(|arg| arg == "--measure") {
        eprintln!(
            "Use --plan, --smoke, --mcp-cycle, --production-probe --hull-bin PATH --idle-after-seconds N, --active-matrix --samples N, or --measure --samples N --hull-bin PATH --idle-after-seconds N."
        );
        std::process::exit(2);
    }

    if samples < 5 {
        return Err(
            "--measure requires at least five samples; use --smoke for short checks".into(),
        );
    }

    let hull_bin = option_path(&args, "--hull-bin")?;
    let idle_after_seconds = option_u64(&args, "--idle-after-seconds")?;
    if idle_after_seconds == 0 {
        return Err("--idle-after-seconds must be greater than zero".into());
    }

    println!(
        "# Split proof: matched active Runtime+MCP and idle production CLI baselines; active cells use the Runtime facade, idle cells use the production hull CLI. No UI/launcher or external provider."
    );
    println!(
        "seat_count,state,sample,path,proof,startup_ms,coordinator_rss_start_kib,coordinator_rss_end_kib,cpu_percent,window_seconds,tree_rss_start_kib,tree_rss_end_kib,child_rss_start_kib,child_rss_end_kib,process_count_start,process_count_end,pids_start,pids_end,fd_count_start,fd_count_end"
    );
    for sample in 1..=samples {
        let active_reference = production::measure_active_cell(0, sample).await?;
        let idle_reference =
            production::measure_cli_idle_cell(&hull_bin, 0, sample, idle_after_seconds).await?;
        for (reference, observation) in [
            ("active-reference", active_reference),
            ("idle-reference", idle_reference),
        ] {
            println!(
                "0,{reference},{sample},{path},{proof},{startup:.3},{rss_start},{rss_end},{cpu:.3},{window:.3},{tree_start},{tree_end},{child_start},{child_end},{count_start},{count_end},{pids_start},{pids_end},{fd_start},{fd_end}",
                path = observation.path,
                proof = observation.proof,
                startup = observation.startup_ms,
                rss_start = observation.process.rss_start_kib,
                rss_end = observation.process.rss_end_kib,
                cpu = observation.process.cpu_percent,
                window = observation.process.elapsed_seconds,
                tree_start = observation.process.process_tree_rss_start_kib,
                tree_end = observation.process.process_tree_rss_end_kib,
                child_start = observation.process.child_rss_start_kib,
                child_end = observation.process.child_rss_end_kib,
                count_start = observation.process.process_count_start,
                count_end = observation.process.process_count_end,
                pids_start = observation.process.pids_start,
                pids_end = observation.process.pids_end,
                fd_start = observation.process.fd_count_start.display(),
                fd_end = observation.process.fd_count_end.display(),
            );
        }
    }
    for seats in [1, 5, 20] {
        for state in ["idle", "active"] {
            for sample in 1..=samples {
                let observation = if state == "idle" {
                    production::measure_cli_idle_cell(&hull_bin, seats, sample, idle_after_seconds)
                        .await?
                } else {
                    production::measure_active_cell(seats, sample).await?
                };
                println!(
                    "{seats},{state},{sample},{path},{proof},{startup:.3},{rss_start},{rss_end},{cpu:.3},{window:.3},{tree_start},{tree_end},{child_start},{child_end},{count_start},{count_end},{pids_start},{pids_end},{fd_start},{fd_end}",
                    path = observation.path,
                    proof = observation.proof,
                    startup = observation.startup_ms,
                    rss_start = observation.process.rss_start_kib,
                    rss_end = observation.process.rss_end_kib,
                    cpu = observation.process.cpu_percent,
                    window = observation.process.elapsed_seconds,
                    tree_start = observation.process.process_tree_rss_start_kib,
                    tree_end = observation.process.process_tree_rss_end_kib,
                    child_start = observation.process.child_rss_start_kib,
                    child_end = observation.process.child_rss_end_kib,
                    count_start = observation.process.process_count_start,
                    count_end = observation.process.process_count_end,
                    pids_start = observation.process.pids_start,
                    pids_end = observation.process.pids_end,
                    fd_start = observation.process.fd_count_start.display(),
                    fd_end = observation.process.fd_count_end.display(),
                );
            }
        }
    }
    Ok(())
}

struct CellObservation {
    path: String,
    proof: String,
    startup_ms: f64,
    process: ProcessSample,
}

#[allow(clippy::too_many_lines)] // Keep one sample's setup, measurement, and teardown auditable.
async fn measure_preliminary_cell(
    seats: usize,
    state: &str,
    sample: usize,
) -> Result<CellObservation, Box<dyn Error>> {
    let root = temporary_root(seats, state, sample)?;
    let store = Store::open(root.join("store.sqlite"))?;
    let (provider, _started) = fixture_provider();
    let runtime = make_runtime(store, &root, provider)?;
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: format!("F6 {state} {seats} seats"),
            root: Some(std::env::temp_dir()),
        })
        .await?;

    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("benchmark/route.toml")?,
        ContentHash::sha256(b"f6 deterministic fixture route"),
    );
    let mut tasks = Vec::with_capacity(seats);
    let mut owners = Vec::with_capacity(seats);
    for _ in 0..seats {
        let seat = SeatId::new();
        owners.push(seat);
        if state == "active" {
            let task = TaskId::new();
            runtime
                .submit(RuntimeCommand::CreateTask {
                    command_id: CommandId::new(),
                    project,
                    task,
                    title: "F6 fixture generation".into(),
                    queue_item: QueueItemId::new(),
                    owner: seat,
                })
                .await?;
            tasks.push(task);
        }
    }

    let observed_activity = Timestamp::now();
    if state == "idle" {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let now = Timestamp::now();
    let path = ProjectRelativePath::new("benchmark/seat.toml")?;
    for seat in &owners {
        let seat = *seat;
        let holder = format!("f6-{state}-{seat}");
        let expires = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(120));
        let lease = runtime
            .acquire_owner(project, seat, holder.clone(), expires)
            .await?;
        let decision = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                lease.fence,
                SourceRevision::new(path.clone(), ContentHash::sha256(b"f6 idle policy")),
                now,
                Some(observed_activity),
                IdlePolicy {
                    enabled: true,
                    idle_after: chrono::Duration::seconds(1),
                },
                LIMIT,
            )
            .await?;
        let expected = if state == "idle" {
            IdleDecision::Dormant
        } else {
            IdleDecision::Awake
        };
        if decision != expected {
            return Err(format!("expected {expected:?}, got {decision:?}").into());
        }
        runtime.release_owner(project, lease.fence, holder).await?;
    }

    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);

    let startup_begin = Instant::now();
    let store = Store::open(root.join("store.sqlite"))?;
    let (provider, started) = fixture_provider();
    let runtime = make_runtime(store, &root, provider)?;
    let snapshot = runtime.startup_snapshot(project, LIMIT).await?;
    let startup_ms = startup_begin.elapsed().as_secs_f64() * 1_000.0;
    if snapshot.project != project || snapshot.seats.len() != seats {
        return Err("startup snapshot did not match the prepared scenario".into());
    }

    let active_runs = if state == "active" {
        let mut handles = Vec::with_capacity(seats);
        for (seat, task) in owners.into_iter().zip(tasks) {
            let runtime = runtime.clone();
            let scope = Scope::new(project, None, None)?;
            let source = source_revision.clone();
            handles.push(tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::new(),
                        task,
                        scope,
                        owner: seat,
                        route: RouteId::from(ROUTE_NAME),
                        route_source: source,
                        messages: vec![Message::new(
                            MessageId::new(),
                            Role::User,
                            vec![ContentBlock::Text {
                                text: "measure fixture runtime".into(),
                            }],
                        )],
                        effort: None,
                        max_output_tokens: Some(8),
                    })
                    .await
            }));
        }
        if seats > 0 {
            tokio::time::timeout(Duration::from_secs(15), async {
                while started.started.load(Ordering::SeqCst) < seats {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await?;
        }
        handles
    } else {
        Vec::new()
    };

    let process = sample_process(WINDOW).await?;
    if active_runs.iter().any(tokio::task::JoinHandle::is_finished) {
        return Err("an active provider run completed before the sampling window ended".into());
    }
    for handle in active_runs {
        handle.await??;
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);
    fs::remove_dir_all(root)?;
    Ok(CellObservation {
        path: if seats == 0 {
            "runtime-zero-seat-reference".into()
        } else {
            "runtime-preliminary".into()
        },
        proof: if seats == 0 {
            format!("no_durable_seats=true;root_removed=true;state={state}")
        } else {
            format!("direct_reconcile=true;root_removed=true;observed_seats={seats}")
        },
        startup_ms,
        process,
    })
}

async fn run_mcp_cycle() -> Result<(), Box<dyn Error>> {
    const MCP_ROUTE: &str = "f6-mcp-fixture-route";
    let root = temporary_root(20, "mcp-cycle", 1)?;
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let project_root_a = root.join("project-a");
    let project_root_b = root.join("project-b");
    fs::create_dir_all(&project_root_a)?;
    fs::create_dir_all(&project_root_b)?;

    let call_log_a = root.join("mcp-a-calls.jsonl");
    let call_log_b = root.join("mcp-b-calls.jsonl");
    let start_marker_a = root.join("mcp-a-started");
    let start_marker_b = root.join("mcp-b-started");
    let exit_marker_a = root.join("mcp-a-exited");
    let exit_marker_b = root.join("mcp-b-exited");
    let registrations = vec![
        stdio_registration(
            project_a,
            &project_root_a,
            &call_log_a,
            &start_marker_a,
            &exit_marker_a,
            "project-a",
        )?,
        stdio_registration(
            project_b,
            &project_root_b,
            &call_log_b,
            &start_marker_b,
            &exit_marker_b,
            "project-b",
        )?,
    ];
    let route_id = RouteId::from(MCP_ROUTE);
    let (held, _) = watch::channel(false);
    let provider_gate = Arc::new(McpProviderGate {
        active: AtomicUsize::new(0),
        held,
    });
    let runtime = make_mcp_runtime(
        &root,
        route_id.clone(),
        provider_gate.clone(),
        registrations,
    )
    .await?;

    create_fixture_project(&runtime, project_a, &project_root_a).await?;
    create_fixture_project(&runtime, project_b, &project_root_b).await?;
    run_project_a_cycle(
        runtime.clone(),
        project_a,
        route_id.clone(),
        provider_gate,
        call_log_a.clone(),
        start_marker_a.clone(),
    )
    .await?;

    run_project_b_isolation(
        &runtime,
        project_b,
        route_id,
        &call_log_a,
        &call_log_b,
        &start_marker_a,
        &start_marker_b,
    )
    .await?;

    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);
    wait_for_marker(&exit_marker_a).await?;
    wait_for_marker(&exit_marker_b).await?;
    println!(
        "mcp_shutdown,project_a_exited={},project_b_exited={}",
        exit_marker_a.exists(),
        exit_marker_b.exists(),
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

async fn make_mcp_runtime(
    root: &Path,
    route_id: RouteId,
    gate: Arc<McpProviderGate>,
    registrations: Vec<McpServerRegistration>,
) -> Result<Runtime, Box<dyn Error>> {
    let provider_id = ProviderId::from("f6-mcp-fixture-provider");
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://fixture.invalid",
        "fixture-mcp-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    Ok(Runtime::new_with_mcp_servers(
        Store::open(root.join("mcp-cycle.sqlite"))?,
        root.join("mcp-cycle-artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "F6 local MCP fixture provider".into(),
            adapter: Arc::new(McpFixtureProvider {
                calls: AtomicUsize::new(0),
                gate,
            }),
        }],
        Vec::new(),
        registrations,
    )
    .await?)
}

async fn run_project_b_isolation(
    runtime: &Runtime,
    project: ProjectId,
    route: RouteId,
    call_log_a: &Path,
    call_log_b: &Path,
    start_marker_a: &Path,
    start_marker_b: &Path,
) -> Result<(), Box<dyn Error>> {
    run_fixture_mcp_work(runtime.clone(), project, SeatId::new(), route).await?;
    if call_log_lines(call_log_a) != 22 || call_log_lines(call_log_b) != 1 {
        return Err("project-scoped MCP calls were not isolated".into());
    }
    verify_mcp_stage(call_log_b, start_marker_b, 1)?;
    println!(
        "mcp_isolation,project_a_calls={},project_b_calls={},project_a_server_starts={},project_b_server_starts={}",
        call_log_lines(call_log_a),
        call_log_lines(call_log_b),
        marker_lines(start_marker_a),
        marker_lines(start_marker_b),
    );
    Ok(())
}

async fn run_project_a_cycle(
    runtime: Runtime,
    project: ProjectId,
    route: RouteId,
    provider_gate: Arc<McpProviderGate>,
    call_log: PathBuf,
    start_marker: PathBuf,
) -> Result<(), Box<dyn Error>> {
    provider_gate.set_held(true);
    let first_work = run_fixture_mcp_work(runtime.clone(), project, SeatId::new(), route.clone());
    tokio::pin!(first_work);
    tokio::select! {
        result = &mut first_work => {
            result?;
            return Err("single MCP work item finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 1) => result?,
    }
    print_mcp_stage(
        "grow-1",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    first_work.await?;

    let seats: Vec<_> = (0..20).map(|_| SeatId::new()).collect();
    provider_gate.set_held(true);
    let growth = seats
        .iter()
        .copied()
        .map(|seat| run_fixture_mcp_work(runtime.clone(), project, seat, route.clone()));
    let growth = futures_util::future::join_all(growth);
    tokio::pin!(growth);
    tokio::select! {
        results = &mut growth => {
            for result in results { result?; }
            return Err("20-work-item MCP stage finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 20) => result?,
    }
    print_mcp_stage(
        "grow-20",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    for result in growth.await {
        result?;
    }
    verify_mcp_stage(&call_log, &start_marker, 21)?;

    let shrink_work = run_fixture_mcp_work(runtime, project, seats[0], route);
    provider_gate.set_held(true);
    tokio::pin!(shrink_work);
    tokio::select! {
        result = &mut shrink_work => {
            result?;
            return Err("shrink MCP work item finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 1) => result?,
    }
    print_mcp_stage(
        "shrink-1",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    shrink_work.await?;
    verify_mcp_stage(&call_log, &start_marker, 22)?;
    Ok(())
}

fn stdio_registration(
    project: ProjectId,
    project_root: &Path,
    call_log: &Path,
    start_marker: &Path,
    exit_marker: &Path,
    identity: &str,
) -> Result<McpServerRegistration, Box<dyn Error>> {
    let server = hull_mcp::StdioServer {
        program: PathBuf::from("python3"),
        arguments: vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../mcp/tests/fixtures/server.py")
                .into_os_string(),
            OsString::from("stdio"),
        ],
        working_directory: project_root.to_path_buf(),
        environment: vec![
            (
                OsString::from("MCP_CALL_LOG"),
                call_log.as_os_str().to_owned(),
            ),
            (
                OsString::from("MCP_START_MARKER"),
                start_marker.as_os_str().to_owned(),
            ),
            (
                OsString::from("MCP_EXIT_MARKER"),
                exit_marker.as_os_str().to_owned(),
            ),
        ],
    };
    let hash = |suffix: &str| ContentHash::sha256(format!("f6-{identity}-{suffix}").as_bytes());
    Ok(McpServerRegistration::stdio(
        project,
        project_root,
        server,
        hash("credential"),
        hash("revision"),
        hash("authorization"),
    )?)
}

async fn create_fixture_project(
    runtime: &Runtime,
    project: ProjectId,
    project_root: &Path,
) -> Result<(), Box<dyn Error>> {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "F6 local MCP fixture".into(),
            root: Some(project_root.to_path_buf()),
        })
        .await?;
    Ok(())
}

async fn run_fixture_mcp_work(
    runtime: Runtime,
    project: ProjectId,
    owner: SeatId,
    route: RouteId,
) -> Result<(), Box<dyn Error>> {
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "F6 local MCP lifecycle".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await?;
    let command = RuntimeCommand::Generate {
        command_id: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        task,
        scope: Scope::new(project, None, None)?,
        owner,
        route,
        route_source: SourceRevision::new(
            ProjectRelativePath::new("benchmark/mcp-route.toml")?,
            ContentHash::sha256(b"f6 local MCP route"),
        ),
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "exercise the local fixture tool".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(8),
    };
    runtime.submit(command).await?;
    Ok(())
}

fn verify_mcp_stage(
    call_log: &Path,
    start_marker: &Path,
    expected_calls: usize,
) -> Result<(), Box<dyn Error>> {
    if call_log_lines(call_log) != expected_calls || marker_lines(start_marker) != 1 {
        return Err(format!(
            "MCP reuse check failed: calls={}, server_starts={}, expected_calls={expected_calls}",
            call_log_lines(call_log),
            marker_lines(start_marker),
        )
        .into());
    }
    Ok(())
}

fn marker_lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |contents| {
        contents.lines().filter(|line| !line.is_empty()).count()
    })
}

fn call_log_lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |contents| {
        contents.lines().filter(|line| !line.is_empty()).count()
    })
}

fn print_mcp_stage(stage: &str, gate: &McpProviderGate, usage: &ProcessTreeUsage) {
    let active_work_items = gate.active.load(Ordering::SeqCst);
    println!(
        "mcp_cycle,stage={stage},barrier=held_provider_responses,active_work_items={active_work_items},runner_rss_kib={},tree_rss_kib={},child_rss_kib={},process_count={},pids={},fd_count={}",
        usage.runner_rss_kib,
        usage.tree_rss_kib,
        usage.child_rss_kib,
        usage.pids.len(),
        usage
            .pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("+"),
        usage.fd_count.display(),
    );
}

async fn wait_for_marker(path: &Path) -> Result<(), Box<dyn Error>> {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

async fn wait_for_active_provider_responses(
    gate: &McpProviderGate,
    target: usize,
) -> Result<(), Box<dyn Error>> {
    tokio::time::timeout(Duration::from_secs(10), async {
        while gate.active.load(Ordering::SeqCst) != target {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "fixture provider did not reach the exact held-response work count",
        )
    })?;
    Ok(())
}

struct StartedProvider {
    started: Arc<AtomicUsize>,
}

fn fixture_provider() -> (Arc<dyn Provider>, StartedProvider) {
    let started = Arc::new(AtomicUsize::new(0));
    (
        Arc::new(FixtureProvider {
            started: started.clone(),
        }),
        StartedProvider { started },
    )
}

fn make_runtime(
    store: Store,
    root: &Path,
    provider: Arc<dyn Provider>,
) -> Result<Runtime, Box<dyn Error>> {
    let provider_id = ProviderId::from("f6-fixture-provider");
    let route_id = RouteId::from(ROUTE_NAME);
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://fixture.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    );
    Ok(Runtime::new(
        store,
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "F6 fixture provider".into(),
            adapter: provider,
        }],
    )?)
}

fn temporary_root(seats: usize, state: &str, sample: usize) -> Result<PathBuf, Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let root = std::env::temp_dir().join(format!(
        "hull-f6-{}-{seats}-{state}-{sample}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root)?;
    Ok(root)
}

async fn sample_process(window: Duration) -> Result<ProcessSample, Box<dyn Error>> {
    sample_process_for_root(std::process::id(), window).await
}

async fn sample_process_for_root(
    pid: u32,
    window: Duration,
) -> Result<ProcessSample, Box<dyn Error>> {
    let sample_started = Instant::now();
    let start = process_tree_usage(pid)?;
    tokio::time::sleep(window).await;
    let end = process_tree_usage(pid)?;
    let elapsed_seconds = sample_started.elapsed().as_secs_f64();
    let cpu_percent =
        ((end.runner_cpu_seconds - start.runner_cpu_seconds).max(0.0) / elapsed_seconds) * 100.0;
    Ok(ProcessSample {
        rss_start_kib: start.runner_rss_kib,
        rss_end_kib: end.runner_rss_kib,
        process_tree_rss_start_kib: start.tree_rss_kib,
        process_tree_rss_end_kib: end.tree_rss_kib,
        child_rss_start_kib: start.child_rss_kib,
        child_rss_end_kib: end.child_rss_kib,
        process_count_start: start.pids.len(),
        process_count_end: end.pids.len(),
        pids_start: start
            .pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("+"),
        pids_end: end
            .pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("+"),
        fd_count_start: start.fd_count,
        fd_count_end: end.fd_count,
        cpu_percent,
        elapsed_seconds,
    })
}

struct ProcessTreeUsage {
    runner_rss_kib: u64,
    tree_rss_kib: u64,
    child_rss_kib: u64,
    runner_cpu_seconds: f64,
    pids: Vec<u32>,
    fd_count: DescriptorSnapshot,
}

struct DescriptorSnapshot {
    per_process: Vec<(u32, Option<usize>)>,
}

impl DescriptorSnapshot {
    fn display(&self) -> String {
        let total = self
            .per_process
            .iter()
            .try_fold(0usize, |total, (_, count)| Some(total + *count.as_ref()?));
        let total = total.map_or_else(|| "unavailable".to_owned(), |value| value.to_string());
        let by_pid = self
            .per_process
            .iter()
            .map(|(pid, count)| {
                count.map_or_else(
                    || format!("{pid}:unavailable"),
                    |value| format!("{pid}:{value}"),
                )
            })
            .collect::<Vec<_>>()
            .join("+");
        format!("sum={total};by_pid={by_pid}")
    }
}

fn process_tree_usage(root_pid: u32) -> Result<ProcessTreeUsage, Box<dyn Error>> {
    let sampler = Command::new("ps")
        .args([
            "-ax", "-o", "pid=", "-o", "ppid=", "-o", "rss=", "-o", "cputime=",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let sampler_pid = sampler.id();
    let output = sampler.wait_with_output()?;
    if !output.status.success() {
        return Err("ps could not read process-tree metrics".into());
    }
    let text = String::from_utf8(output.stdout)?;
    let mut parents = HashMap::new();
    let mut rss_by_pid = HashMap::new();
    let mut cpu_by_pid = HashMap::new();
    for line in text.lines() {
        let mut columns = line.split_whitespace();
        let (Some(pid), Some(parent), Some(rss), Some(cpu)) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            continue;
        };
        let (Ok(pid), Ok(parent), Ok(rss), Ok(cpu)) = (
            pid.parse::<u32>(),
            parent.parse::<u32>(),
            rss.parse::<u64>(),
            parse_cpu_time(cpu),
        ) else {
            continue;
        };
        parents.insert(pid, parent);
        rss_by_pid.insert(pid, rss);
        cpu_by_pid.insert(pid, cpu);
    }
    // The process listing includes the `ps` subprocess launched to collect it. Exclude it so
    // instrumentation is not reported as workload RSS/process count or passed to `lsof`.
    parents.remove(&sampler_pid);
    rss_by_pid.remove(&sampler_pid);
    cpu_by_pid.remove(&sampler_pid);
    let runner_rss_kib = *rss_by_pid
        .get(&root_pid)
        .ok_or_else(|| format!("ps omitted benchmark process {root_pid}"))?;
    let runner_cpu_seconds = *cpu_by_pid
        .get(&root_pid)
        .ok_or("ps omitted benchmark CPU time")?;
    let mut pids = vec![root_pid];
    let mut seen = HashSet::from([root_pid]);
    let mut index = 0;
    while index < pids.len() {
        let parent = pids[index];
        for (&pid, &ppid) in &parents {
            if ppid == parent && seen.insert(pid) {
                pids.push(pid);
            }
        }
        index += 1;
    }
    pids.sort_unstable();
    let tree_rss_kib: u64 = pids.iter().filter_map(|pid| rss_by_pid.get(pid)).sum();
    let child_rss_kib = tree_rss_kib.saturating_sub(runner_rss_kib);
    let fd_count = file_descriptor_count(&pids);
    Ok(ProcessTreeUsage {
        runner_rss_kib,
        tree_rss_kib,
        child_rss_kib,
        runner_cpu_seconds,
        pids,
        fd_count,
    })
}

fn file_descriptor_count(pids: &[u32]) -> DescriptorSnapshot {
    let per_process = pids
        .iter()
        .map(|pid| {
            let count = Command::new("lsof")
                .args(["-n", "-P", "-p", &pid.to_string(), "-Ff"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| {
                    String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .filter(|line| {
                            line.strip_prefix('f')
                                .is_some_and(|value| value.parse::<u32>().is_ok())
                        })
                        .count()
                });
            (*pid, count)
        })
        .collect();
    DescriptorSnapshot { per_process }
}

fn sample_count(args: &[String]) -> Result<usize, Box<dyn Error>> {
    let Some(index) = args.iter().position(|arg| arg == "--samples") else {
        return Ok(DEFAULT_SAMPLES);
    };
    let value = args
        .get(index + 1)
        .ok_or("--samples requires a positive integer")?;
    let samples = value.parse::<usize>()?;
    if samples == 0 {
        return Err("--samples must be greater than zero".into());
    }
    Ok(samples)
}

fn option_path(args: &[String], name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let index = args
        .iter()
        .position(|arg| arg == name)
        .ok_or_else(|| format!("--measure requires {name} PATH"))?;
    let value = args
        .get(index + 1)
        .ok_or_else(|| format!("{name} requires a path"))?;
    Ok(PathBuf::from(value))
}

fn option_u64(args: &[String], name: &str) -> Result<u64, Box<dyn Error>> {
    let index = args
        .iter()
        .position(|arg| arg == name)
        .ok_or_else(|| format!("--measure requires {name} SECONDS"))?;
    let value = args
        .get(index + 1)
        .ok_or_else(|| format!("{name} requires a positive integer"))?;
    Ok(value.parse()?)
}

fn parse_cpu_time(value: &str) -> Result<f64, Box<dyn Error>> {
    let parts = value
        .split(':')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()?;
    let seconds = match parts.as_slice() {
        [minutes, seconds] => minutes * 60.0 + seconds,
        [hours, minutes, seconds] => hours * 3_600.0 + minutes * 60.0 + seconds,
        _ => return Err(format!("unrecognized ps CPU time {value:?}").into()),
    };
    Ok(seconds)
}
