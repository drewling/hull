//! Runtime-only footprint harness. No UI, network provider, or production launcher is involved.
//!
//! Run with `cargo run -p hull-runtime --example f6-footprint -- --run`.

use futures_util::{StreamExt, stream};
use hull_core::{
    AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision, TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, DisclosureApprovals,
    DisclosureCategory, Provider, ProviderError, ProviderEvent, ProviderFuture, ProviderId,
    ProviderRequest, ProviderStream, Route, RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use std::{
    env, fs,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::time::{sleep, sleep_until};
use tokio_util::sync::CancellationToken;

const WINDOW: Duration = Duration::from_secs(20);
const SAMPLES: usize = 3;
const COUNTS: [usize; 4] = [0, 1, 5, 20];
const ROUTE_ID: &str = "f6-fixture-route";
const PROVIDER_ID: &str = "f6-fixture-provider";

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
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.started.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            let events = stream::once(async {
                sleep(WINDOW).await;
                Ok(ProviderEvent::TextDelta("fixture output".to_owned()))
            })
            .chain(stream::once(async { Ok(ProviderEvent::Completed) }));
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

#[derive(Clone, Copy)]
struct ProcessSample {
    rss_kib: u64,
    cpu_seconds: f64,
}

#[derive(Clone)]
struct CellSample {
    count: usize,
    state: &'static str,
    sample: usize,
    startup_ms: f64,
    peak_rss_kib: u64,
    cpu_percent: f64,
    started_at: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let run = env::args().any(|arg| arg == "--run");
    if !run {
        println!(
            "Runtime-only F6 harness: 0-seat reference plus 1/5/20 logical owner tasks, quiet and active; 3 samples per cell, 20-second windows.\nNo UI, network provider, MCP server, or production launcher.\nRun: cargo run -p hull-runtime --example f6-footprint -- --run"
        );
        return Ok(());
    }

    println!(
        "{{\"kind\":\"metadata\",\"scope\":\"Runtime-only; real SQLite Store; in-process fixture provider; no UI\",\"window_seconds\":20,\"samples_per_cell\":3,\"process_id\":{}}}",
        std::process::id()
    );
    let mut all_samples = Vec::new();
    for count in COUNTS {
        let states: &[&str] = if count == 0 {
            &["quiet_reference"]
        } else {
            &["quiet", "active"]
        };
        for state in states {
            for sample in 1..=SAMPLES {
                let result = run_sample(count, state, sample).await?;
                println!(
                    "{{\"kind\":\"sample\",\"logical_owners\":{},\"state\":\"{}\",\"sample\":{},\"started_at\":\"{}\",\"runtime_startup_ms\":{:.3},\"peak_rss_kib\":{},\"cpu_percent_of_one_core\":{:.3}}}",
                    result.count,
                    result.state,
                    result.sample,
                    result.started_at,
                    result.startup_ms,
                    result.peak_rss_kib,
                    result.cpu_percent
                );
                all_samples.push(result);
            }
        }
    }
    for count in COUNTS {
        for state in if count == 0 {
            vec!["quiet_reference"]
        } else {
            vec!["quiet", "active"]
        } {
            let mut rows: Vec<_> = all_samples
                .iter()
                .filter(|row| row.count == count && row.state == state)
                .collect();
            if rows.is_empty() {
                continue;
            }
            rows.sort_by_key(|row| row.peak_rss_kib);
            let median_rss = rows[rows.len() / 2].peak_rss_kib;
            let min_rss = rows.first().expect("nonempty").peak_rss_kib;
            let max_rss = rows.last().expect("nonempty").peak_rss_kib;
            let mut cpu: Vec<_> = rows.iter().map(|row| row.cpu_percent).collect();
            cpu.sort_by(f64::total_cmp);
            let median_cpu = cpu[cpu.len() / 2];
            let mut startup: Vec<_> = rows.iter().map(|row| row.startup_ms).collect();
            startup.sort_by(f64::total_cmp);
            let median_startup = startup[startup.len() / 2];
            let min_startup = startup.first().copied().unwrap_or_default();
            let max_startup = startup.last().copied().unwrap_or_default();
            println!(
                r#"{{"kind":"summary","logical_owners":{count},"state":"{state}","median_peak_rss_kib":{median_rss},"rss_range_kib":[{min_rss},{max_rss}],"median_cpu_percent_of_one_core":{median_cpu:.3},"median_runtime_startup_ms":{median_startup:.3},"runtime_startup_range_ms":[{min_startup:.3},{max_startup:.3}]}}"#
            );
        }
    }
    eprintln!(
        "Note: owner/task count is a workload proxy, not a persisted seat roster. Quiet means a live Runtime with no submitted work, not F5b durable dormancy. The zero-owner row is a coordinator reference and has no active-work cell."
    );
    Ok(())
}

async fn run_sample(
    count: usize,
    state: &'static str,
    sample: usize,
) -> Result<CellSample, Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("project"))?;
    let started = Arc::new(AtomicUsize::new(0));
    let route_id = RouteId::from(ROUTE_ID);
    let provider_id = ProviderId::from(PROVIDER_ID);
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "http://fixture.invalid",
        "fixed-fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: [Capability::Streaming].into_iter().collect(),
        },
        DisclosureApprovals::from_iter([DisclosureCategory::Project]),
    );
    let provider = Arc::new(FixtureProvider {
        started: started.clone(),
    });
    let before_startup = Instant::now();
    let store = Store::open(root.join("store.sqlite"))?;
    let runtime = Runtime::new(
        store,
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "F6 local fixture".to_owned(),
            adapter: provider,
        }],
    )?;
    let startup_ms = before_startup.elapsed().as_secs_f64() * 1000.0;

    let project = ProjectId::new();
    let commands = prepare_workload(&runtime, project, count).await?;

    let mut handles = Vec::new();
    if state == "active" {
        for command in commands {
            let runtime = runtime.clone();
            handles.push(tokio::spawn(async move { runtime.submit(command).await }));
        }
        tokio::time::timeout(Duration::from_secs(15), async {
            while started.load(Ordering::SeqCst) < count {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
    }

    let (started_at, peak_rss, cpu_percent) = observe_window().await?;

    for handle in handles {
        handle.await??;
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(CellSample {
        count,
        state: if state == "quiet_reference" {
            "quiet_reference"
        } else {
            state
        },
        sample,
        startup_ms,
        peak_rss_kib: peak_rss,
        cpu_percent,
        started_at,
    })
}

async fn prepare_workload(
    runtime: &Runtime,
    project: ProjectId,
    count: usize,
) -> Result<Vec<RuntimeCommand>, Box<dyn std::error::Error>> {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "F6 footprint fixture".to_owned(),
        })
        .await?;
    let mut commands = Vec::with_capacity(count);
    for index in 0..count {
        let task = TaskId::new();
        let owner = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: format!("fixture owner {index}"),
                queue_item: QueueItemId::new(),
                owner,
            })
            .await?;
        commands.push(generate_command(project, task, owner));
    }
    Ok(commands)
}

async fn observe_window() -> Result<(String, u64, f64), Box<dyn std::error::Error>> {
    let wall_start = Instant::now();
    let started_at = chrono::Utc::now().to_rfc3339();
    let first_process_sample = process_sample()?;
    let mut peak_rss = first_process_sample.rss_kib;
    let initial_cpu = first_process_sample.cpu_seconds;
    let deadline = tokio::time::Instant::now() + WINDOW;
    while tokio::time::Instant::now() < deadline {
        sleep_until((tokio::time::Instant::now() + Duration::from_secs(1)).min(deadline)).await;
        peak_rss = peak_rss.max(process_sample()?.rss_kib);
    }
    let window_seconds = wall_start.elapsed().as_secs_f64();
    let cpu_end = process_sample()?.cpu_seconds;
    let cpu_percent = ((cpu_end - initial_cpu).max(0.0) / window_seconds) * 100.0;
    Ok((started_at, peak_rss, cpu_percent))
}

fn generate_command(project: ProjectId, task: TaskId, owner: SeatId) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id: CommandId::new(),
        run: RunId::new(),
        attempt: AttemptId::new(),
        task,
        scope: Scope::new(project, None, None).expect("valid project scope"),
        owner,
        route: RouteId::from(ROUTE_ID),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/f6.toml").expect("valid path"),
            ContentHash::sha256(b"fixed F6 fixture route"),
        ),
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "fixed F6 fixture prompt".to_owned(),
            }],
        )],
        max_output_tokens: Some(16),
    }
}

fn process_sample() -> Result<ProcessSample, Box<dyn std::error::Error>> {
    let output = Command::new("ps")
        .args([
            "-o",
            "rss=",
            "-o",
            "time=",
            "-p",
            &std::process::id().to_string(),
        ])
        .output()?;
    if !output.status.success() {
        return Err("ps failed to report this process".into());
    }
    let text = String::from_utf8(output.stdout)?;
    let mut fields = text.split_whitespace();
    let rss_kib = fields.next().ok_or("RSS unavailable")?.parse::<u64>()?;
    let cpu_seconds = parse_cpu_time(fields.next().ok_or("CPU time unavailable")?)?;
    Ok(ProcessSample {
        rss_kib,
        cpu_seconds,
    })
}

fn parse_cpu_time(value: &str) -> Result<f64, Box<dyn std::error::Error>> {
    let (days, time) = value
        .split_once('-')
        .map_or(Ok((0.0, value)), |(days, time)| {
            days.parse::<f64>().map(|days| (days, time))
        })?;
    let parts: Vec<_> = time.split(':').collect();
    let seconds = match parts.as_slice() {
        [minutes, seconds] => minutes.parse::<f64>()? * 60.0 + seconds.parse::<f64>()?,
        [hours, minutes, seconds] => {
            hours.parse::<f64>()? * 3600.0
                + minutes.parse::<f64>()? * 60.0
                + seconds.parse::<f64>()?
        }
        _ => return Err("unrecognized ps CPU-time format".into()),
    };
    Ok(days * 86_400.0 + seconds)
}
