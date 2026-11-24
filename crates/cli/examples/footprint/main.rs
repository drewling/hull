//! Measure the real desktop `RuntimeHost` against isolated SQLite stores.
//! SQLite-open time is measured from launchd submit until the app opens its store; it is not the
//! first-frame metric. RSS sampling requires the production first-usable-shell trace, then waits
//! ten seconds before taking eleven one-second `ps` samples. The raw CSV records each window's
//! minimum and maximum; idle CPU uses the measured sample-window duration.
//!
//! Build the release app with `cargo build --locked --release -p hull-app`, then run:
//! `HULL_SCRATCH_DIR=/tmp/hull-footprint cargo run --locked -p hull-cli --example footprint -- --app-bin "${CARGO_TARGET_DIR:-$HOME/.hull-target}/release/hull-app"`.
//! Five interleaved samples each at 1, 5 and 20 durable seats.

#[cfg(not(target_os = "macos"))]
compile_error!("the desktop footprint runner currently requires macOS");

mod first_frame;

use first_frame::{process_cpu_seconds, sample_process_rss, wait_for_first_usable_frame};
use hull_core::{ProjectId, SeatId};
use hull_runtime::{Runtime, ShutdownMode, Store};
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
const SEAT_COUNTS: [usize; 3] = [1, 5, 20];
const FIRST_USABLE_FRAME_TIMEOUT: Duration = Duration::from_secs(60);
const SETTLE_SECONDS: u64 = 10;
const IDLE_SECONDS: u64 = 10;
const RSS_SAMPLE_COUNT: usize = IDLE_SECONDS as usize + 1;
const RSS_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const ADDED_SEAT_RSS_GROWTH_FACTOR: f64 = 1.2;
const START_TIMEOUT: Duration = Duration::from_secs(90);

struct FootprintThresholds {
    app_binary_bytes: u64,
    idle_rss_per_seat_kib: u64,
}

struct CohortMeasurement {
    seats: usize,
    first_usable_frame_ms: f64,
    sqlite_open_ms: f64,
    idle_rss_kib: u64,
    idle_rss_window_min_kib: u64,
    idle_rss_window_max_kib: u64,
    idle_cpu_percent: f64,
}

struct RunMeasurement {
    first_usable_frame_ms: f64,
    sqlite_open_ms: f64,
    idle_seconds: f64,
    idle_rss_min_kib: u64,
    idle_rss_kib: u64,
    idle_rss_max_kib: u64,
    idle_cpu_percent: f64,
}

struct CohortSamples {
    seats: usize,
    first_usable_frame_ms: Vec<f64>,
    sqlite_open_ms: Vec<f64>,
    idle_rss_kib: Vec<u64>,
    idle_rss_window_min_kib: Vec<u64>,
    idle_rss_window_max_kib: Vec<u64>,
    idle_cpu_percent: Vec<f64>,
}

fn footprint_threshold(contents: &str, key: &str) -> Result<u64, Box<dyn Error>> {
    let mut entries = contents.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next() == Some(key)).then(|| (fields.next(), fields.next().is_none()))
    });
    let (value, valid) = entries.next().ok_or_else(|| format!("missing {key}"))?;
    if !valid || entries.next().is_some() {
        return Err(format!("invalid {key}").into());
    }
    let value = value
        .ok_or_else(|| format!("missing value for {key}"))?
        .parse::<u64>()?;
    if value == 0 {
        return Err(format!("zero {key} threshold").into());
    }
    Ok(value)
}

fn load_footprint_thresholds() -> Result<FootprintThresholds, Box<dyn Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let contents = fs::read_to_string(root.join("scripts/check.baseline"))?;
    Ok(FootprintThresholds {
        app_binary_bytes: footprint_threshold(&contents, "footprint_app_binary_bytes")?,
        idle_rss_per_seat_kib: footprint_threshold(&contents, "footprint_idle_rss_per_seat_kib")?,
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let app = app_binary_argument()?;
    let app_binary_bytes = fs::metadata(&app)?.len();
    let thresholds = load_footprint_thresholds()?;
    if app_binary_bytes > thresholds.app_binary_bytes {
        return Err(format!(
            "footprint regression: app binary {app_binary_bytes} bytes exceeds limit {}",
            thresholds.app_binary_bytes
        )
        .into());
    }
    let output = default_output_dir()?;
    fs::create_dir(&output)?;
    let output = output.canonicalize()?;
    let mut raw = File::create(output.join("observations.csv"))?;
    writeln!(
        raw,
        "app_binary_bytes,seats,sample,first_usable_frame_ms,sqlite_open_ms,settle_seconds,idle_seconds,rss_sample_count,idle_rss_window_min_kib,idle_rss_kib,idle_rss_window_max_kib,idle_cpu_percent"
    )?;
    let measurements = measure_cohorts(&app, app_binary_bytes, &output, &mut raw).await?;
    print_report(app_binary_bytes, &measurements, &output, &thresholds);
    check_measurements(&measurements, &thresholds)?;
    println!("footprint baselines: PASS (binary size and 20% added-seat RSS allowance)");
    Ok(())
}

fn app_binary_argument() -> Result<PathBuf, Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--app-bin") {
        return Err("usage: footprint --app-bin <release-hull-app>".into());
    }
    let app = PathBuf::from(args.next().ok_or("--app-bin needs a path")?).canonicalize()?;
    if args.next().is_some() {
        return Err("unexpected arguments".into());
    }
    Ok(app)
}

async fn measure_cohorts(
    app: &Path,
    app_binary_bytes: u64,
    output: &Path,
    raw: &mut File,
) -> Result<Vec<CohortMeasurement>, Box<dyn Error>> {
    let mut cohorts = SEAT_COUNTS
        .iter()
        .map(|seats| CohortSamples {
            seats: *seats,
            first_usable_frame_ms: Vec::with_capacity(SAMPLES),
            sqlite_open_ms: Vec::with_capacity(SAMPLES),
            idle_rss_kib: Vec::with_capacity(SAMPLES),
            idle_rss_window_min_kib: Vec::with_capacity(SAMPLES),
            idle_rss_window_max_kib: Vec::with_capacity(SAMPLES),
            idle_cpu_percent: Vec::with_capacity(SAMPLES),
        })
        .collect::<Vec<_>>();
    // Interleave cohorts so system-load drift cannot bias a whole seat count.
    for sample in 1..=SAMPLES {
        for cohort in &mut cohorts {
            let seats = cohort.seats;
            let data = output.join(format!("seats-{seats}-sample-{sample}"));
            seed(&data, seats).await?;
            let run = measure(app, &data, seats, sample, output)?;
            writeln!(
                raw,
                "{app_binary_bytes},{seats},{sample},{:.3},{:.3},{SETTLE_SECONDS},{:.3},{RSS_SAMPLE_COUNT},{},{},{},{:.3}",
                run.first_usable_frame_ms,
                run.sqlite_open_ms,
                run.idle_seconds,
                run.idle_rss_min_kib,
                run.idle_rss_kib,
                run.idle_rss_max_kib,
                run.idle_cpu_percent
            )?;
            raw.flush()?;
            cohort.first_usable_frame_ms.push(run.first_usable_frame_ms);
            cohort.sqlite_open_ms.push(run.sqlite_open_ms);
            cohort.idle_rss_kib.push(run.idle_rss_kib);
            cohort.idle_rss_window_min_kib.push(run.idle_rss_min_kib);
            cohort.idle_rss_window_max_kib.push(run.idle_rss_max_kib);
            cohort.idle_cpu_percent.push(run.idle_cpu_percent);
        }
    }
    let mut measurements = Vec::with_capacity(cohorts.len());
    for cohort in cohorts {
        measurements.push(CohortMeasurement {
            seats: cohort.seats,
            first_usable_frame_ms: median_f64(cohort.first_usable_frame_ms)?,
            sqlite_open_ms: median_f64(cohort.sqlite_open_ms)?,
            idle_rss_kib: median_u64(cohort.idle_rss_kib)?,
            idle_rss_window_min_kib: median_u64(cohort.idle_rss_window_min_kib)?,
            idle_rss_window_max_kib: median_u64(cohort.idle_rss_window_max_kib)?,
            idle_cpu_percent: median_f64(cohort.idle_cpu_percent)?,
        });
    }
    Ok(measurements)
}

fn print_report(
    app_binary_bytes: u64,
    measurements: &[CohortMeasurement],
    output: &Path,
    thresholds: &FootprintThresholds,
) {
    println!(
        "app binary: {app_binary_bytes} bytes (limit {})",
        thresholds.app_binary_bytes
    );
    println!(
        "seats | samples | first usable frame median ms | SQLite open median ms | idle RSS median [window min..max] KiB | idle CPU median %"
    );
    for measurement in measurements {
        println!(
            "{:>5} | {:>7} | {:>28.3} | {:>22.3} | {:>8} [{:>8}..{:>8}] | {:>17.3}",
            measurement.seats,
            SAMPLES,
            measurement.first_usable_frame_ms,
            measurement.sqlite_open_ms,
            measurement.idle_rss_kib,
            measurement.idle_rss_window_min_kib,
            measurement.idle_rss_window_max_kib,
            measurement.idle_cpu_percent
        );
    }
    if let Some(single) = measurements
        .iter()
        .find(|measurement| measurement.seats == 1)
    {
        for measurement in measurements
            .iter()
            .filter(|measurement| measurement.seats > 1)
        {
            let delta = i128::from(measurement.idle_rss_kib) - i128::from(single.idle_rss_kib);
            let per_seat = delta as f64 / (measurement.seats - 1) as f64;
            println!(
                "added-seat RSS at {} seats: {per_seat:.1} KiB (baseline {} KiB, limit {:.1})",
                measurement.seats,
                thresholds.idle_rss_per_seat_kib,
                thresholds.idle_rss_per_seat_kib as f64 * ADDED_SEAT_RSS_GROWTH_FACTOR
            );
        }
    }
    println!("raw_csv={}", output.join("observations.csv").display());
}

fn check_measurements(
    measurements: &[CohortMeasurement],
    thresholds: &FootprintThresholds,
) -> Result<(), Box<dyn Error>> {
    let single = measurements
        .iter()
        .find(|measurement| measurement.seats == 1)
        .ok_or("missing one-seat footprint measurement")?;
    for measurement in measurements
        .iter()
        .filter(|measurement| measurement.seats > 1)
    {
        let delta = i128::from(measurement.idle_rss_kib) - i128::from(single.idle_rss_kib);
        let per_seat = delta as f64 / (measurement.seats - 1) as f64;
        require_growth_limit(
            per_seat,
            thresholds.idle_rss_per_seat_kib,
            &format!("added-seat RSS at {} seats", measurement.seats),
        )?;
    }
    Ok(())
}

fn within_growth_limit(measured: f64, baseline: u64) -> bool {
    measured <= baseline as f64 * ADDED_SEAT_RSS_GROWTH_FACTOR
}

fn require_growth_limit(measured: f64, baseline: u64, metric: &str) -> Result<(), Box<dyn Error>> {
    if within_growth_limit(measured, baseline) {
        Ok(())
    } else {
        Err(format!("footprint regression: {metric} {measured:.3} exceeds baseline {baseline} by more than 20%").into())
    }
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
    let project = match runtime
        .create_project(project, "Footprint sample".into(), workspace)
        .await?
    {
        hull_core::ProjectCreationOutcome::Created(project)
        | hull_core::ProjectCreationOutcome::AlreadyExists(project) => project,
    };
    fs::write(data.join("project-id"), format!("{project}\n"))?;
    runtime.shutdown(ShutdownMode::Drain).await?;

    // Opening through the production CLI bootstrap creates the real default Lead seat.
    let (runtime, selected) = hull_cli::open_runtime(data).await?;
    if selected != project {
        return Err("scratch data directory selected an unexpected project".into());
    }
    for index in 1..seat_count {
        runtime
            .create_seat(
                project,
                SeatId::new(),
                format!("Footprint seat {index}"),
                "Builder".into(),
            )
            .await?;
    }
    let roster = runtime.project_roster(project, seat_count + 1).await?;
    if roster.seats.len() != seat_count || roster.has_more {
        return Err(format!("seeded {} seats, expected {seat_count}", roster.seats.len()).into());
    }
    runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "The benchmark waits for the app to settle before sampling RSS."
)]
fn measure(
    app: &Path,
    data: &Path,
    seats: usize,
    sample: usize,
    output: &Path,
) -> Result<RunMeasurement, Box<dyn Error>> {
    let label = format!(
        "dev.hull.footprint.{}.{}.{}",
        std::process::id(),
        seats,
        sample
    );
    let mut job = Job {
        label: label.clone(),
        pid: None,
        cleanup_attempted: false,
    };
    let stdout_path = output.join(format!("app-{seats}-{sample}.out"));
    let stderr_path = output.join(format!("app-{seats}-{sample}.err"));
    let start = Instant::now();
    let mut tmpdir = std::ffi::OsString::from("TMPDIR=");
    tmpdir.push(std::env::temp_dir());
    let status = Command::new("launchctl")
        .args(["submit", "-l", &label, "-o"])
        .arg(stdout_path)
        .args(["-e"])
        .arg(&stderr_path)
        .args(["--", "/usr/bin/env"])
        .arg(format!(
            "HULL_KEYCHAIN_SERVICE_SUFFIX=footprint-{}",
            std::process::id()
        ))
        .arg(format!("HOME={}", std::env::var("HOME")?))
        .arg(format!("SHELL={}", std::env::var("SHELL")?))
        .arg(format!("PATH={}", std::env::var("PATH")?))
        .arg("RUST_LOG=hull_startup=info")
        .arg(tmpdir)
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
    let sqlite_open_ms = start.elapsed().as_secs_f64() * 1_000.0;
    let (first_usable_frame_ms, runtime_error) =
        wait_for_first_usable_frame(&stderr_path, pid, FIRST_USABLE_FRAME_TIMEOUT)?;
    if runtime_error {
        return Err(
            "runtime startup ended in a retryable error; RSS sampling requires a ready shell"
                .into(),
        );
    }
    thread::sleep(Duration::from_secs(SETTLE_SECONDS));
    let cpu_start = process_cpu_seconds(pid)?;
    let idle_start = Instant::now();
    let (rss_min_kib, rss_kib, rss_max_kib) = sample_process_rss(pid)?;
    let idle_seconds = idle_start.elapsed().as_secs_f64();
    let idle_cpu_percent = (process_cpu_seconds(pid)? - cpu_start) * 100.0 / idle_seconds;
    if idle_cpu_percent < 0.0 {
        return Err("process CPU time moved backwards during idle sample".into());
    }
    job.cleanup()?;
    Ok(RunMeasurement {
        first_usable_frame_ms,
        sqlite_open_ms,
        idle_seconds,
        idle_rss_min_kib: rss_min_kib,
        idle_rss_kib: rss_kib,
        idle_rss_max_kib: rss_max_kib,
        idle_cpu_percent,
    })
}

struct Job {
    label: String,
    pid: Option<i32>,
    cleanup_attempted: bool,
}
impl Job {
    fn cleanup(&mut self) -> Result<(), Box<dyn Error>> {
        if self.cleanup_attempted {
            return Ok(());
        }
        self.cleanup_attempted = true;
        let status = Command::new("launchctl")
            .args(["remove", &self.label])
            .status()
            .map_err(|error| format!("could not remove footprint launch service: {error}"))?;
        if !status.success() {
            return Err(format!("launchctl remove failed for {}: {status}", self.label).into());
        }
        if let Some(pid) = self.pid.take() {
            // Only signal the PID previously observed for this uniquely labelled scratch job.
            if !process_is_running(pid)? || !signal_process(pid, libc::SIGTERM)? {
                return Ok(());
            }
            if wait_for_process_exit(pid, 50)? {
                return Ok(());
            }
            if signal_process(pid, libc::SIGKILL)? && !wait_for_process_exit(pid, 10)? {
                return Err(format!("footprint process {pid} remained alive after SIGKILL").into());
            }
        }
        Ok(())
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if !self.cleanup_attempted
            && let Err(error) = self.cleanup()
        {
            eprintln!("could not clean up footprint launch service: {error}");
        }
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
        if !process_is_running(pid)? {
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

fn process_is_running(pid: i32) -> Result<bool, Box<dyn Error>> {
    for attempt in 0..2 {
        let output = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()?;
        if output.status.success() {
            let state = String::from_utf8(output.stdout)?;
            let state = state.trim();
            return Ok(!state.is_empty() && !matches!(state.chars().next(), Some('Z' | 'X')));
        }
        if output.status.code() == Some(1) && output.stdout.is_empty() && output.stderr.is_empty() {
            // launchd can publish a new PID just before ps can see it.
            if attempt == 0 {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            return Ok(false);
        }
        return Err(format!(
            "could not inspect footprint process {pid}: {}",
            output.status
        )
        .into());
    }
    Ok(false)
}

fn signal_process(pid: i32, signal: i32) -> Result<bool, Box<dyn Error>> {
    if unsafe { libc::kill(pid, signal) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(false);
    }
    Err(format!("could not signal footprint process {pid} with {signal}: {error}").into())
}

fn wait_for_process_exit(pid: i32, attempts: usize) -> Result<bool, Box<dyn Error>> {
    for _ in 0..attempts {
        if !process_is_running(pid)? {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(!process_is_running(pid)?)
}

fn default_output_dir() -> Result<PathBuf, Box<dyn Error>> {
    let root = std::env::var_os("HULL_SCRATCH_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".hull/scratch")))
        .ok_or("set HULL_SCRATCH_DIR or HOME for the footprint output")?;
    fs::create_dir_all(&root)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    Ok(root.join(format!("hull-footprint-{stamp}")))
}

fn median_f64(mut values: Vec<f64>) -> Result<f64, Box<dyn Error>> {
    values.sort_by(f64::total_cmp);
    values
        .get(values.len() / 2)
        .copied()
        .ok_or_else(|| "cannot compute median from no samples".into())
}

fn median_u64(mut values: Vec<u64>) -> Result<u64, Box<dyn Error>> {
    values.sort_unstable();
    values
        .get(values.len() / 2)
        .copied()
        .ok_or_else(|| "cannot compute median from no samples".into())
}

#[cfg(test)]
mod tests {
    use super::{Job, process_is_running, signal_process, within_growth_limit};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        os::{unix::fs::PermissionsExt, unix::process::ExitStatusExt},
        process::{Command, Stdio},
    };

    const FIXTURE_CHILD: &str = "HULL_FOOTPRINT_TEARDOWN_CHILD";
    const FIXTURE_EVENTS: &str = "HULL_FOOTPRINT_TEARDOWN_EVENTS";
    const FIXTURE_MODE: &str = "HULL_FOOTPRINT_TEARDOWN_MODE";
    const FIXTURE_REMOVED: &str = "HULL_FOOTPRINT_TEARDOWN_REMOVED";
    const FIXTURE_PS_COUNT: &str = "HULL_FOOTPRINT_PS_COUNT";
    const PROCESS_PROBE_CHILD: &str = "HULL_FOOTPRINT_PROCESS_PROBE_CHILD";
    const PROCESS_PROBE_COUNT: &str = "HULL_FOOTPRINT_PROCESS_PROBE_COUNT";

    #[test]
    fn footprint_process_probe_retries_a_transient_missing_pid() {
        if std::env::var_os(PROCESS_PROBE_CHILD).is_some() {
            let pid = i32::try_from(std::process::id()).expect("test PID fits i32");
            assert!(process_is_running(pid).expect("retry process probe"));
            return;
        }

        let scratch = tempfile::tempdir().expect("create process probe fixture");
        let bin = scratch.path().join("bin");
        fs::create_dir(&bin).expect("create process probe bin");
        let ps = bin.join("ps");
        fs::write(
            &ps,
            r#"#!/bin/sh
if [ ! -f "$HULL_FOOTPRINT_PROCESS_PROBE_COUNT" ]; then
  : > "$HULL_FOOTPRINT_PROCESS_PROBE_COUNT"
  exit 1
fi
printf 'S\n'
"#,
        )
        .expect("write transient process probe");
        fs::set_permissions(&ps, fs::Permissions::from_mode(0o700))
            .expect("make process probe executable");
        let count = scratch.path().join("ps-count");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").expect("read PATH")
        );
        let output = Command::new(std::env::current_exe().expect("current test executable"))
            .args([
                "--exact",
                "tests::footprint_process_probe_retries_a_transient_missing_pid",
                "--nocapture",
            ])
            .env(PROCESS_PROBE_CHILD, "1")
            .env(PROCESS_PROBE_COUNT, &count)
            .env("PATH", path)
            .output()
            .expect("run isolated process probe fixture");
        assert!(
            output.status.success(),
            "fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            count.is_file(),
            "the first process probe should be transient"
        );
    }

    #[test]
    fn footprint_job_removes_its_label_before_signalling_its_tracked_pid() {
        run_teardown_fixture(
            "success",
            "tests::footprint_job_removes_its_label_before_signalling_its_tracked_pid",
        );
    }

    #[test]
    fn footprint_job_does_not_signal_when_label_removal_fails() {
        run_teardown_fixture(
            "failure",
            "tests::footprint_job_does_not_signal_when_label_removal_fails",
        );
    }

    #[test]
    fn footprint_job_reports_failed_process_probe() {
        run_teardown_fixture(
            "probe-failure",
            "tests::footprint_job_reports_failed_process_probe",
        );
    }

    #[test]
    fn footprint_job_reports_process_alive_after_sigkill() {
        run_teardown_fixture(
            "kill-confirmation-failure",
            "tests::footprint_job_reports_process_alive_after_sigkill",
        );
    }

    #[test]
    fn signal_errors_are_reported_and_missing_process_is_not_an_error() {
        let current_pid = i32::try_from(std::process::id()).expect("test PID fits i32");
        assert!(signal_process(current_pid, i32::MAX).is_err());
        assert!(!signal_process(i32::MAX, libc::SIGTERM).expect("missing PID is already stopped"));
    }

    fn run_teardown_fixture(mode: &str, test_name: &str) {
        if std::env::var_os(FIXTURE_CHILD).is_some() {
            run_teardown_fixture_child(mode);
            return;
        }

        let scratch = tempfile::tempdir().expect("create teardown fixture directory");
        let bin = scratch.path().join("bin");
        fs::create_dir(&bin).expect("create fake launchctl directory");
        let launchctl = bin.join("launchctl");
        fs::write(
            &launchctl,
            "#!/bin/sh\n[ \"$1\" = remove ] && [ \"$2\" = fixture ] || exit 2\nprintf 'remove\\n' >> \"$HULL_FOOTPRINT_TEARDOWN_EVENTS\"\nif [ \"$HULL_FOOTPRINT_TEARDOWN_MODE\" = failure ]; then exit 42; fi\n: > \"$HULL_FOOTPRINT_TEARDOWN_REMOVED\"\n",
        )
        .expect("write fake launchctl");
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o700))
            .expect("make fake launchctl executable");
        let ps_script = match mode {
            "probe-failure" => Some(
                "#!/bin/sh\nif [ -f \"$HULL_FOOTPRINT_PS_COUNT\" ]; then exit 42; fi\n: > \"$HULL_FOOTPRINT_PS_COUNT\"\nprintf 'S\\n'\n",
            ),
            "kill-confirmation-failure" => Some("#!/bin/sh\nprintf 'S\\n'\n"),
            _ => None,
        };
        if let Some(script) = ps_script {
            let ps = bin.join("ps");
            fs::write(&ps, script).expect("write fake ps");
            fs::set_permissions(&ps, fs::Permissions::from_mode(0o700))
                .expect("make fake ps executable");
        }

        let events = scratch.path().join("events");
        let removed = scratch.path().join("removed");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").expect("read PATH")
        );
        let output = Command::new(std::env::current_exe().expect("current test executable"))
            .args(["--exact", test_name, "--nocapture"])
            .env(FIXTURE_CHILD, "1")
            .env(FIXTURE_MODE, mode)
            .env(FIXTURE_EVENTS, &events)
            .env(FIXTURE_REMOVED, &removed)
            .env(FIXTURE_PS_COUNT, scratch.path().join("ps-count"))
            .env("PATH", path)
            .output()
            .expect("run isolated teardown fixture");
        assert!(
            output.status.success(),
            "fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = match mode {
            "success" | "probe-failure" => "start\nremove\nterm\n",
            "failure" => "start\nremove\nsafe\n",
            "kill-confirmation-failure" => "start\nremove\n",
            _ => panic!("unknown teardown fixture mode {mode}"),
        };
        assert_eq!(
            fs::read_to_string(events).expect("read teardown events"),
            expected
        );
    }

    fn spawn_teardown_fixture_app(
        mode: &str,
    ) -> (std::process::Child, BufReader<std::process::ChildStdout>) {
        let fixture_mode = std::env::var(FIXTURE_MODE).expect("read fixture mode");
        let path = std::env::var_os("PATH").expect("read fixture PATH");
        let launchctl = std::env::split_paths(&path)
            .next()
            .expect("fixture PATH starts with fake launchctl")
            .join("launchctl");
        assert!(
            fs::read_to_string(launchctl)
                .expect("read fake launchctl")
                .contains(FIXTURE_MODE)
        );
        assert_eq!(fixture_mode, mode);

        let mut app = Command::new("python3")
            .arg("-c")
            .arg(
                "import os, signal, sys\nfrom pathlib import Path\nevents = Path(os.environ['HULL_FOOTPRINT_TEARDOWN_EVENTS'])\nremoved = Path(os.environ['HULL_FOOTPRINT_TEARDOWN_REMOVED'])\nmode = os.environ['HULL_FOOTPRINT_TEARDOWN_MODE']\nwith events.open('a') as log: log.write('start\\n')\ndef terminate(_signal, _frame):\n    with events.open('a') as log:\n        if not removed.exists(): log.write('relaunch\\n')\n        log.write('term\\n')\n    raise SystemExit(0)\nif mode == 'kill-confirmation-failure':\n    signal.signal(signal.SIGTERM, signal.SIG_IGN)\nelse:\n    signal.signal(signal.SIGTERM, terminate)\nprint('ready', flush=True)\nif mode == 'failure':\n    sys.stdin.readline()\n    with events.open('a') as log: log.write('safe\\n')\n    print('checked', flush=True)\nelse:\n    signal.pause()\n",
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start fake footprint process");
        let mut stdout = BufReader::new(app.stdout.take().expect("capture fixture readiness"));
        let mut ready = String::new();
        stdout
            .read_line(&mut ready)
            .expect("wait for fixture readiness");
        assert_eq!(ready.trim(), "ready");
        (app, stdout)
    }

    fn run_failed_removal_fixture(
        mut app: std::process::Child,
        mut stdout: BufReader<std::process::ChildStdout>,
        mut job: Job,
    ) {
        let cleanup_result = job.cleanup();
        let remained_running = app.try_wait().expect("check tracked process").is_none();
        if remained_running {
            writeln!(
                app.stdin.as_mut().expect("open fixture control pipe"),
                "check"
            )
            .expect("request fixture signal check");
            let mut checked = String::new();
            stdout
                .read_line(&mut checked)
                .expect("wait for fixture signal check");
            assert_eq!(checked.trim(), "checked");
        }
        app.wait().expect("reap fixture process");
        let error = cleanup_result.err().map(|error| error.to_string());
        assert!(
            error
                .as_deref()
                .is_some_and(|error| error.contains("launchctl remove failed")),
            "cleanup failure must be reported, got {error:?}"
        );
        let events =
            fs::read_to_string(std::env::var(FIXTURE_EVENTS).expect("read fixture event path"))
                .expect("read events after fixture cleanup");
        assert!(
            remained_running,
            "failed removal must not signal tracked PID"
        );
        assert_eq!(events, "start\nremove\nsafe\n");
    }

    fn run_teardown_fixture_child(mode: &str) {
        let (mut app, stdout) = spawn_teardown_fixture_app(mode);
        let pid = i32::try_from(app.id()).expect("fixture PID fits i32");
        let mut job = Job {
            label: "fixture".into(),
            pid: Some(pid),
            cleanup_attempted: false,
        };

        match mode {
            "success" => {
                job.cleanup()
                    .expect("remove label and stop tracked process");
                assert!(app.wait().expect("wait for tracked process").success());
            }
            "failure" => run_failed_removal_fixture(app, stdout, job),
            "probe-failure" => {
                let error = job.cleanup().err().map(|error| error.to_string());
                assert!(
                    error
                        .as_deref()
                        .is_some_and(|error| error.contains("could not inspect footprint process")),
                    "process probe failure must be reported, got {error:?}"
                );
                assert!(
                    app.wait()
                        .expect("reap terminated fixture process")
                        .success()
                );
            }
            "kill-confirmation-failure" => {
                let error = job.cleanup().err().map(|error| error.to_string());
                assert!(
                    error
                        .as_deref()
                        .is_some_and(|error| error.contains("remained alive after SIGKILL")),
                    "post-kill liveness failure must be reported, got {error:?}"
                );
                let status = app.wait().expect("reap killed fixture process");
                assert_eq!(status.signal(), Some(libc::SIGKILL));
            }
            _ => panic!("unknown teardown fixture mode {mode}"),
        }
    }

    #[test]
    fn footprint_launch_passes_its_scratch_tmpdir_to_the_app() {
        const CHILD: &str = "HULL_FOOTPRINT_TMPDIR_CHILD";
        const ARGS: &str = "HULL_FOOTPRINT_TMPDIR_ARGS";
        if std::env::var_os(CHILD).is_some() {
            let output = std::path::Path::new(&std::env::var(ARGS).expect("fixture output"))
                .parent()
                .expect("fixture directory")
                .to_path_buf();
            assert!(super::measure(&output.join("app"), &output, 1, 1, &output).is_err());
            return;
        }

        let scratch = tempfile::tempdir().expect("fixture directory");
        let bin = scratch.path().join("bin");
        let temp = scratch.path().join("tmp");
        fs::create_dir(&bin).expect("fixture bin");
        fs::create_dir(&temp).expect("fixture temp");
        let launchctl = bin.join("launchctl");
        fs::write(
            &launchctl,
            "#!/bin/sh\nif [ \"$1\" = submit ]; then\n  while [ \"$1\" != -- ]; do shift; done\n  shift\n  unset TMPDIR\n  \"$@\"\n  exit $?\nfi\nexit 0\n",
        )
        .expect("fake launchctl");
        fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o700)).expect("executable");
        let app = scratch.path().join("app");
        fs::write(
            &app,
            "#!/bin/sh\nprintf '%s' \"${TMPDIR-}\" > \"$HULL_FOOTPRINT_TMPDIR_ARGS\"\nexit 9\n",
        )
        .expect("fake app");
        fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).expect("executable");
        let args = scratch.path().join("args");
        let status = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "tests::footprint_launch_passes_its_scratch_tmpdir_to_the_app",
            ])
            .env(CHILD, "1")
            .env(ARGS, &args)
            .env("TMPDIR", &temp)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").expect("PATH")),
            )
            .status()
            .expect("run fixture");
        assert!(status.success());
        let child_tmpdir = fs::read_to_string(args).expect("captured app environment");
        assert_eq!(child_tmpdir, temp.to_string_lossy());
    }

    #[test]
    fn footprint_growth_limit_allows_twenty_percent_but_rejects_more() {
        assert!(within_growth_limit(320.4, 267));
        assert!(!within_growth_limit(320.5, 267));
    }
}
