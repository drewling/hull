//! Runtime-only footprint baseline using the public Runtime and `SQLite` Store.
//!
//! Run with `cargo run -p hull-runtime --example f6_footprint -- --measure`.
//! The harness includes this process, a two-thread Tokio executor, Runtime, Store, and a fixture
//! provider. It does not include the desktop UI, launcher, MCP servers, or external providers.

use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::lifecycle::{IdleDecision, IdlePolicy};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

const WINDOW: Duration = Duration::from_secs(20);
const PROVIDER_HOLD: Duration = Duration::from_secs(27);
const SAMPLES: usize = 3;
const LIMIT: usize = 10_000;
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

struct ProcessSample {
    rss_start_kib: u64,
    rss_end_kib: u64,
    cpu_percent: f64,
    elapsed_seconds: f64,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    hull_runtime::diagnostics::init();
    if std::env::args().any(|arg| arg == "--plan") {
        println!("seat_count,state,sample,window_seconds");
        for seats in [0, 1, 5, 20] {
            for state in ["idle", "active"] {
                for sample in 1..=SAMPLES {
                    println!("{seats},{state},{sample},{}", WINDOW.as_secs());
                }
            }
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--smoke") {
        for state in ["idle", "active"] {
            for sample in 1..=SAMPLES {
                let observation = Box::pin(measure_cell(1, state, sample)).await?;
                println!(
                    "smoke,1,{state},{sample},startup_ms={:.3},rss_start_kib={},rss_end_kib={},cpu_percent={:.3}",
                    observation.startup_ms,
                    observation.process.rss_start_kib,
                    observation.process.rss_end_kib,
                    observation.process.cpu_percent,
                );
            }
        }
        return Ok(());
    }
    if !std::env::args().any(|arg| arg == "--measure") {
        eprintln!(
            "Runtime-only, no UI, fixture-provider measurement. Use --plan, --smoke, or --measure."
        );
        std::process::exit(2);
    }

    println!("# Runtime-only; no UI/launcher/MCP; fixture provider; current-process RSS and CPU");
    println!(
        "seat_count,state,sample,startup_ms,rss_start_kib,rss_end_kib,cpu_percent,window_seconds"
    );
    for seats in [0, 1, 5, 20] {
        for state in ["idle", "active"] {
            for sample in 1..=SAMPLES {
                let observation = Box::pin(measure_cell(seats, state, sample)).await?;
                println!(
                    "{seats},{state},{sample},{:.3},{},{},{:.3},{:.3}",
                    observation.startup_ms,
                    observation.process.rss_start_kib,
                    observation.process.rss_end_kib,
                    observation.process.cpu_percent,
                    observation.process.elapsed_seconds,
                );
            }
        }
    }
    Ok(())
}

struct CellObservation {
    startup_ms: f64,
    process: ProcessSample,
}

#[allow(clippy::too_many_lines)] // Keep one sample's setup, measurement, and teardown auditable.
async fn measure_cell(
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
        let lease = runtime.acquire_owner(seat, holder.clone(), expires).await?;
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
        runtime.release_owner(lease.fence, holder).await?;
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
        startup_ms,
        process,
    })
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
    let pid = std::process::id();
    let sample_started = Instant::now();
    let (rss_start_kib, cpu_start) = process_usage(pid)?;
    tokio::time::sleep(window).await;
    let (rss_end_kib, cpu_end) = process_usage(pid)?;
    let elapsed_seconds = sample_started.elapsed().as_secs_f64();
    let cpu_percent = ((cpu_end - cpu_start).max(0.0) / elapsed_seconds) * 100.0;
    Ok(ProcessSample {
        rss_start_kib,
        rss_end_kib,
        cpu_percent,
        elapsed_seconds,
    })
}

fn process_usage(pid: u32) -> Result<(u64, f64), Box<dyn Error>> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-o", "cputime=", "-p", &pid.to_string()])
        .output()?;
    if !output.status.success() {
        return Err("ps could not read the benchmark process metrics".into());
    }
    let text = String::from_utf8(output.stdout)?;
    let mut columns = text.split_whitespace();
    let rss_kib = columns
        .next()
        .ok_or("ps output did not include RSS")?
        .parse::<u64>()?;
    let cpu = columns.next().ok_or("ps output did not include CPU time")?;
    Ok((rss_kib, parse_cpu_time(cpu)?))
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
