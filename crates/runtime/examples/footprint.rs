//! Measure the real desktop `RuntimeHost` against isolated SQLite stores.
//! Startup is measured from launchd submit until the app process opens its SQLite store.
//! Idle RSS is sampled after the app has remained up for ten seconds.
//!
//! Build the release app with `cargo build --locked --release -p hull-app`, then run:
//! `HULL_CAPTURE_SKIP_DOTENV=1 HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1 cargo run --locked -p hull-runtime --example footprint -- --app-bin "${CARGO_TARGET_DIR:-$HOME/.hull-target}/release/hull-app"`.
//! Five samples each at 1 and 10 durable seats; no provider work is started.

#[cfg(not(target_os = "macos"))]
compile_error!("the desktop footprint runner currently requires macOS");

use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};
use std::{
    error::Error,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SAMPLES: usize = 5;
const IDLE_SECONDS: u64 = 10;
const START_TIMEOUT: Duration = Duration::from_secs(90);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let app = option(&args, "--app-bin")?.canonicalize()?;
    let output = if args.iter().any(|arg| arg == "--output-dir") {
        option(&args, "--output-dir")?
    } else {
        default_output_dir()?
    };
    if output.exists() {
        return Err(format!("output directory already exists: {}", output.display()).into());
    }
    fs::create_dir_all(&output)?;
    let output = output.canonicalize()?;
    let mut raw = File::create(output.join("observations.csv"))?;
    writeln!(
        raw,
        "seats,sample,startup_to_sqlite_open_ms,idle_seconds,idle_rss_kib"
    )?;
    let mut results = Vec::new();

    for seats in [1, 10] {
        let mut group = Vec::new();
        for sample in 1..=SAMPLES {
            let data = output.join(format!("seats-{seats}-sample-{sample}"));
            seed(&data, seats).await?;
            let (startup_ms, rss_kib) = measure(&app, &data, seats, sample, &output)?;
            writeln!(
                raw,
                "{seats},{sample},{startup_ms:.3},{IDLE_SECONDS},{rss_kib}"
            )?;
            raw.flush()?;
            println!(
                "sample seats={seats} n={sample}: startup_to_sqlite_open_ms={startup_ms:.3} idle_rss_kib={rss_kib}"
            );
            group.push((startup_ms, rss_kib));
        }
        results.push((seats, group));
    }

    for (seats, samples) in &results {
        let startup = samples.iter().map(|sample| sample.0).collect::<Vec<_>>();
        let rss = samples.iter().map(|sample| sample.1).collect::<Vec<_>>();
        println!(
            "seats={seats} startup_to_sqlite_open_median_ms={:.3} startup_range_ms={:.3}..{:.3} idle_rss_median_kib={} idle_rss_range_kib={}..{}",
            median_f64(startup.clone()),
            min_f64(&startup),
            max_f64(&startup),
            median_u64(rss.clone()),
            min_u64(&rss),
            max_u64(&rss)
        );
    }
    let baseline_rss = i128::from(median_u64(
        results[0].1.iter().map(|sample| sample.1).collect(),
    ));
    let expanded_rss = i128::from(median_u64(
        results[1].1.iter().map(|sample| sample.1).collect(),
    ));
    let delta = expanded_rss - baseline_rss;
    let per_seat_tenths = (delta * 10 + delta.signum() * 4) / 9;
    let sign = if per_seat_tenths < 0 { "-" } else { "" };
    let magnitude = per_seat_tenths.unsigned_abs();
    println!(
        "idle_rss_delta_per_added_seat_kib={sign}{}.{}",
        magnitude / 10,
        magnitude % 10
    );
    println!("raw_csv={}", output.join("observations.csv").display());
    Ok(())
}

async fn seed(data: &Path, seat_count: usize) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(data)?;
    let workspace = data.join("workspace");
    fs::create_dir_all(&workspace)?;
    let project = ProjectId::new();
    fs::write(data.join("project-id"), format!("{project}\n"))?;
    let runtime = Runtime::new(
        Store::open(data.join("hull.sqlite"))?,
        data.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Footprint sample".into(),
            root: Some(workspace),
        })
        .await?;
    runtime.shutdown(ShutdownMode::Drain).await?;

    // Opening through the production CLI bootstrap creates the real default Lead seat.
    let (runtime, selected) = hull_runtime::cli::open_runtime(data).await?;
    if selected != project {
        return Err("scratch data directory selected an unexpected project".into());
    }
    for index in 1..seat_count {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: SeatId::new(),
                name: format!("Footprint seat {index}"),
                role: "Builder".into(),
            })
            .await?;
    }
    let roster = runtime.project_roster(project, seat_count + 1).await?;
    if roster.seats.len() != seat_count || roster.has_more {
        return Err(format!("seeded {} seats, expected {seat_count}", roster.seats.len()).into());
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

fn measure(
    app: &Path,
    data: &Path,
    seats: usize,
    sample: usize,
    output: &Path,
) -> Result<(f64, u64), Box<dyn Error>> {
    let label = format!(
        "dev.hull.footprint.{}.{}.{}",
        std::process::id(),
        seats,
        sample
    );
    let mut job = Job {
        label: label.clone(),
        pid: None,
    };
    let stdout_path = output.join(format!("app-{seats}-{sample}.out"));
    let stderr_path = output.join(format!("app-{seats}-{sample}.err"));
    let start = Instant::now();
    let status = Command::new("launchctl")
        .args(["submit", "-l", &label, "-o"])
        .arg(stdout_path)
        .args(["-e"])
        .arg(stderr_path)
        .args([
            "--",
            "/usr/bin/env",
            "HULL_CAPTURE_SKIP_DOTENV=1",
            "HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1",
        ])
        .arg(format!("HOME={}", std::env::var("HOME")?))
        .arg(app)
        .arg("--data-dir")
        .arg(data)
        .status()?;
    if !status.success() {
        return Err(format!("launchctl submit failed: {status}").into());
    }
    let pid = wait_for_pid(&label, START_TIMEOUT)?;
    job.pid = Some(pid);
    let database = data.join("hull.sqlite");
    wait_for_database(pid, &database, START_TIMEOUT)?;
    let startup_ms = start.elapsed().as_secs_f64() * 1_000.0;
    thread::sleep(Duration::from_secs(IDLE_SECONDS));
    let rss = process_rss(pid)?;
    drop(job);
    Ok((startup_ms, rss))
}

struct Job {
    label: String,
    pid: Option<i32>,
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            // Only the uniquely labelled scratch measurement process is signalled.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            for _ in 0..50 {
                if !process_exists(pid) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if process_exists(pid) {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        let _ = Command::new("launchctl")
            .args(["remove", &self.label])
            .status();
    }
}

fn wait_for_pid(label: &str, timeout: Duration) -> Result<i32, Box<dyn Error>> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        let output = Command::new("launchctl").arg("list").output()?;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.last().copied() == Some(label)
                && let Some(pid) = fields.first().and_then(|value| value.parse().ok())
            {
                return Ok(pid);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("timed out waiting for launchd job {label}").into())
}

fn wait_for_database(pid: i32, database: &Path, timeout: Duration) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let database = database.to_string_lossy();
    while start.elapsed() < timeout {
        if !process_exists(pid) {
            return Err(format!("desktop host exited during startup: {pid}").into());
        }
        let output = Command::new("lsof")
            .args(["-p", &pid.to_string()])
            .output()?;
        if String::from_utf8_lossy(&output.stdout).contains(database.as_ref()) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("desktop host did not open its SQLite database: {database}").into())
}

fn process_rss(pid: i32) -> Result<u64, Box<dyn Error>> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()?;
    Ok(String::from_utf8(output.stdout)?.trim().parse()?)
}

fn process_exists(pid: i32) -> bool {
    Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "pid="])
        .output()
        .is_ok_and(|output| !output.stdout.is_empty())
}

fn option(args: &[String], name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let index = args
        .iter()
        .position(|arg| arg == name)
        .ok_or_else(|| format!("missing {name}"))?;
    args.get(index + 1)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} needs a path").into())
}

fn default_output_dir() -> Result<PathBuf, Box<dyn Error>> {
    let root = std::env::var_os("JCODE_SCRATCH_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".jcode/scratch")))
        .ok_or("set JCODE_SCRATCH_DIR or HOME for the footprint output")?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    Ok(root.join(format!("hull-footprint-{stamp}")))
}

fn median_f64(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}
fn median_u64(mut values: Vec<u64>) -> u64 {
    values.sort_unstable();
    values[values.len() / 2]
}
fn min_f64(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::INFINITY, f64::min)
}
fn max_f64(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}
fn min_u64(values: &[u64]) -> u64 {
    values.iter().copied().min().unwrap_or_default()
}
fn max_u64(values: &[u64]) -> u64 {
    values.iter().copied().max().unwrap_or_default()
}
