use super::{CommandId, Runtime, RuntimeCommand, SeatId, Timestamp, marker_lines, wait_for_marker};
use hull_core::ProjectId;
use hull_providers::RouteId;
use hull_runtime::ShutdownMode;
use hull_runtime::cli;
use std::{
    collections::HashSet,
    error::Error,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

const READINESS_TIMEOUT: Duration = Duration::from_secs(90);
const SQLITE_OPEN_RETRY_LIMIT: usize = 20;

pub(super) async fn measure_active_cell(
    seat_count: usize,
    sample: usize,
) -> Result<super::CellObservation, Box<dyn Error>> {
    let root = super::temporary_root(seat_count, "active-production", sample)?;
    let project_root = root.join("project");
    fs::create_dir_all(&project_root)?;
    let call_log = root.join("mcp-calls.jsonl");
    let start_marker = root.join("mcp-started");
    let exit_marker = root.join("mcp-exited");
    let project = ProjectId::new();
    let route = RouteId::from("f6-mcp-fixture-route");
    let (held, _) = watch::channel(false);
    let gate = Arc::new(super::McpProviderGate {
        active: AtomicUsize::new(0),
        held,
    });
    let registration = super::stdio_registration(
        project,
        &project_root,
        &call_log,
        &start_marker,
        &exit_marker,
        &format!("active-{seat_count}-{sample}"),
    )?;

    let startup_begin = Instant::now();
    let runtime =
        super::make_mcp_runtime(&root, route.clone(), gate.clone(), vec![registration]).await?;
    super::create_fixture_project(&runtime, project, &project_root).await?;

    let mut seats = Vec::with_capacity(seat_count);
    for index in 0..seat_count {
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: format!("F6 seat {index}"),
                role: "Builder".into(),
            })
            .await?;
        seats.push(seat);
    }
    verify_runtime_roster(&runtime, project, &seats).await?;
    super::wait_for_marker(&start_marker).await?;

    gate.set_held(true);
    let work =
        futures_util::future::join_all(seats.iter().copied().map(|seat| {
            super::run_fixture_mcp_work(runtime.clone(), project, seat, route.clone())
        }));
    tokio::pin!(work);
    if seat_count > 0 {
        tokio::select! {
            result = &mut work => {
                for item in result { item?; }
                return Err("active fixture work completed before reaching the held MCP-response barrier".into());
            }
            result = super::wait_for_active_provider_responses(&gate, seat_count) => result?,
        }
    }
    if super::call_log_lines(&call_log) != seat_count || super::marker_lines(&start_marker) != 1 {
        return Err(format!(
            "active MCP evidence mismatch: calls={}, starts={}, expected={seat_count}",
            super::call_log_lines(&call_log),
            super::marker_lines(&start_marker),
        )
        .into());
    }

    let startup_ms = startup_begin.elapsed().as_secs_f64() * 1_000.0;
    let process = super::sample_process(super::WINDOW).await?;
    if gate.active.load(Ordering::SeqCst) != seat_count {
        return Err(format!(
            "active MCP provider barrier fell below {seat_count} during sampling: {}",
            gate.active.load(Ordering::SeqCst),
        )
        .into());
    }
    gate.set_held(false);
    for result in work.await {
        result?;
    }
    verify_runtime_roster(&runtime, project, &seats).await?;
    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);
    super::wait_for_marker(&exit_marker).await?;
    if !exit_marker.exists() {
        return Err("active MCP child did not write its Drain exit marker".into());
    }

    Ok(super::CellObservation {
        path: "runtime-facade-active+mcp".into(),
        proof: format!(
            "durable_seats={seat_count};held_streams={seat_count};mcp_calls={};mcp_starts=1;drain_exit=true;root={}",
            super::call_log_lines(&call_log),
            root.display(),
        ),
        startup_ms,
        process,
    })
}

#[allow(clippy::too_many_lines)]
pub(super) async fn measure_cli_idle_cell(
    hull_bin: &Path,
    seat_count: usize,
    sample: usize,
    idle_after_seconds: u64,
) -> Result<super::CellObservation, Box<dyn Error>> {
    let hull_bin = hull_bin.canonicalize()?;
    let root = super::temporary_root(seat_count, "cli-idle-production", sample)?;
    let project_root = root.join("project");
    let data_dir = root.join("data");
    fs::create_dir_all(&project_root)?;
    fs::create_dir_all(&data_dir)?;
    let project = ProjectId::new();
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string())?;
    let call_log = root.join("mcp-calls.jsonl");
    let start_marker = root.join("mcp-started");
    let exit_marker = root.join("mcp-exited");
    write_project_mcp_config(&project_root, &call_log, &start_marker, &exit_marker)?;

    let seats = seed_cli_project(&data_dir, &project_root, project, seat_count).await?;
    if seats.len() != seat_count {
        return Err(format!(
            "seeded {} durable seats, expected {seat_count}",
            seats.len()
        )
        .into());
    }
    wait_for_marker(&exit_marker).await?;
    if marker_lines(&start_marker) != 1 || !exit_marker.exists() {
        return Err(
            "seed Runtime MCP setup did not start and drain exactly one fixture process".into(),
        );
    }
    fs::remove_file(&start_marker)?;
    fs::remove_file(&exit_marker)?;
    fs::remove_file(&call_log).ok();

    let log_path = root.join("hull-run.log");
    let stdout = File::create(&log_path)?;
    let stderr = stdout.try_clone()?;
    let idle_arg = idle_after_seconds.to_string();
    let startup_begin = Instant::now();
    let mut command = Command::new(&hull_bin);
    command
        .args(["run", "--idle-after-seconds", &idle_arg])
        .current_dir(&project_root)
        .env("HULL_DATA_DIR", &data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let child = command.spawn()?;
    let mut child = ChildGuard::new(child);
    let pid = child.id();
    if let Err(error) = wait_for_cli_start(child.child_mut(), &start_marker).await {
        let _ = interrupt_child(pid);
        let _ = wait_child_exit(child.child_mut(), Duration::from_secs(10)).await;
        return Err(error);
    }
    let startup_ms = startup_begin.elapsed().as_secs_f64() * 1_000.0;
    if seat_count == 0 {
        // Empty projects satisfy the idle predicate before the host has started.
        // Wait through the first production coordinator poll before sampling.
        tokio::time::sleep(Duration::from_secs(6)).await;
    }
    let dormant_evidence =
        wait_for_cli_dormancy(child.child_mut(), &data_dir, project, &seats).await;
    let dormant_evidence = match dormant_evidence {
        Ok(evidence) => evidence,
        Err(error) => {
            let _ = interrupt_child(pid);
            let _ = wait_child_exit(child.child_mut(), Duration::from_secs(10)).await;
            return Err(error);
        }
    };
    let process = super::sample_process_for_root(pid, super::WINDOW).await?;
    interrupt_child(pid)?;
    let status = wait_child_exit(child.child_mut(), Duration::from_secs(30)).await?;
    if !status.success() {
        return Err(format!("Hull CLI exited unsuccessfully after SIGINT: {status}").into());
    }
    wait_for_marker(&exit_marker).await?;
    if !exit_marker.exists() {
        return Err("production CLI Drain did not close its MCP fixture child".into());
    }
    child.disarm();
    let after_drain = read_lifecycle_evidence(&data_dir, project, &seats)?;
    if after_drain.dormant_seats != seat_count || after_drain.released_owners != seat_count {
        return Err(format!(
            "post-Drain state changed: dormant={}, released_owners={}, expected={seat_count}",
            after_drain.dormant_seats, after_drain.released_owners
        )
        .into());
    }

    fs::remove_file(&exit_marker)?;
    verify_reopen_and_owner_reacquisition(&data_dir, &project_root, project, &seats).await?;
    wait_for_marker(&exit_marker).await?;
    if marker_lines(&start_marker) != 2 || !exit_marker.exists() {
        return Err(
            "MCP fixture process was not started and drained by both CLI host lifetimes".into(),
        );
    }

    Ok(super::CellObservation {
        path: "production-cli-idle".into(),
        proof: format!(
            "durable_seats={seat_count};dormant_seats={};released_owners={};timeout_s={idle_after_seconds};mcp_starts=2;mcp_drains=2;reopen_reacquire=true;root={};cli_log={}",
            dormant_evidence.dormant_seats,
            dormant_evidence.released_owners,
            root.display(),
            log_path.display(),
        ),
        startup_ms,
        process,
    })
}

async fn seed_cli_project(
    data_dir: &Path,
    project_root: &Path,
    expected_project: ProjectId,
    expected_seats: usize,
) -> Result<Vec<SeatId>, Box<dyn Error>> {
    let previous_dir = std::env::current_dir()?;
    std::env::set_current_dir(project_root)?;
    let result = async {
        let (runtime, project) = cli::open_runtime(data_dir).await?;
        if project != expected_project {
            let _ = runtime.shutdown(ShutdownMode::Drain).await;
            return Err("CLI seed opened an unexpected project identity".into());
        }
        let operation: Result<Vec<SeatId>, Box<dyn Error>> = async {
            let snapshot = runtime
                .seat_view_snapshot(project, super::ROSTER_LIMIT)
                .await?;
            let mut seats = snapshot
                .seats
                .iter()
                .map(|seat| seat.seat)
                .collect::<Vec<_>>();
            if seats.len() > expected_seats {
                return Err(format!(
                    "CLI created {} seats before seeding, expected no more than {expected_seats}",
                    seats.len()
                )
                .into());
            }
            while seats.len() < expected_seats {
                let seat = SeatId::new();
                runtime
                    .submit(RuntimeCommand::CreateSeat {
                        command_id: CommandId::new(),
                        project,
                        seat,
                        name: format!("F6 CLI seat {}", seats.len()),
                        role: "Builder".into(),
                    })
                    .await?;
                seats.push(seat);
            }
            let final_snapshot = runtime
                .seat_view_snapshot(project, super::ROSTER_LIMIT)
                .await?;
            let actual = final_snapshot
                .seats
                .iter()
                .map(|seat| seat.seat)
                .collect::<HashSet<_>>();
            if actual.len() != expected_seats || seats.iter().any(|seat| !actual.contains(seat)) {
                return Err("CLI seed roster did not match the requested durable seat IDs".into());
            }
            Ok(seats)
        }
        .await;
        let shutdown = runtime.shutdown(ShutdownMode::Drain).await;
        let seats = operation?;
        shutdown?;
        Ok(seats)
    }
    .await;
    std::env::set_current_dir(previous_dir)?;
    result
}

async fn verify_reopen_and_owner_reacquisition(
    data_dir: &Path,
    project_root: &Path,
    project: ProjectId,
    seats: &[SeatId],
) -> Result<(), Box<dyn Error>> {
    let previous_dir = std::env::current_dir()?;
    std::env::set_current_dir(project_root)?;
    let result = async {
        let (runtime, reopened_project) = cli::open_runtime(data_dir).await?;
        if reopened_project != project {
            let _ = runtime.shutdown(ShutdownMode::Drain).await;
            return Err("reopened CLI host changed the durable project identity".into());
        }
        let operation = async {
            runtime.reconcile_startup(project, super::LIMIT).await?;
            verify_runtime_roster(&runtime, project, seats).await?;
            let snapshot = runtime.startup_snapshot(project, super::LIMIT).await?;
            if snapshot
                .seats
                .iter()
                .any(|seat| seat.state != hull_store::SeatLifecycleState::Dormant)
            {
                return Err(
                    "reopened Runtime did not retain Dormant for every CLI-idled seat".into(),
                );
            }
            let mut leases = Vec::with_capacity(seats.len());
            for seat in seats {
                let now = Timestamp::now();
                let expires = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60));
                leases.push(
                    runtime
                        .acquire_owner(project, *seat, format!("f6-reopen-{seat}"), expires)
                        .await?,
                );
            }
            for (seat, lease) in seats.iter().zip(leases) {
                runtime
                    .release_owner(project, lease.fence, format!("f6-reopen-{seat}"))
                    .await?;
            }
            Ok::<_, Box<dyn Error>>(())
        }
        .await;
        let shutdown = runtime.shutdown(ShutdownMode::Drain).await;
        operation?;
        shutdown?;
        Ok::<_, Box<dyn Error>>(())
    }
    .await;
    std::env::set_current_dir(previous_dir)?;
    result
}

async fn verify_runtime_roster(
    runtime: &Runtime,
    project: ProjectId,
    expected_seats: &[SeatId],
) -> Result<(), Box<dyn Error>> {
    let snapshot = runtime
        .seat_view_snapshot(project, super::ROSTER_LIMIT)
        .await?;
    let actual = snapshot
        .seats
        .iter()
        .map(|seat| seat.seat)
        .collect::<HashSet<_>>();
    if snapshot.project != project
        || actual.len() != expected_seats.len()
        || expected_seats.iter().any(|seat| !actual.contains(seat))
    {
        return Err("Runtime roster did not match the seeded durable project and seat IDs".into());
    }
    Ok(())
}

struct LifecycleEvidence {
    dormant_seats: usize,
    released_owners: usize,
}

async fn wait_for_cli_start(
    child: &mut std::process::Child,
    marker: &Path,
) -> Result<(), Box<dyn Error>> {
    tokio::time::timeout(READINESS_TIMEOUT, async {
        loop {
            if let Some(status) = child.try_wait()? {
                return Err(format!("Hull CLI exited before MCP readiness: {status}").into());
            }
            if marker.exists() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| -> Box<dyn Error> {
        "timed out waiting for production CLI MCP readiness".into()
    })?
}

async fn wait_for_cli_dormancy(
    child: &mut std::process::Child,
    data_dir: &Path,
    project: ProjectId,
    seats: &[SeatId],
) -> Result<LifecycleEvidence, Box<dyn Error>> {
    let mut consecutive_sqlite_open_failures = 0;
    let result: Result<LifecycleEvidence, Box<dyn Error>> =
        tokio::time::timeout(READINESS_TIMEOUT, async {
            loop {
                if let Some(status) = child.try_wait()? {
                    return Err(format!("Hull CLI exited before idle readiness: {status}").into());
                }
                let evidence = match read_lifecycle_evidence(data_dir, project, seats) {
                    Ok(evidence) => {
                        consecutive_sqlite_open_failures = 0;
                        evidence
                    }
                    Err(error) if error.to_string().contains("unable to open database file") => {
                        consecutive_sqlite_open_failures += 1;
                        if consecutive_sqlite_open_failures >= SQLITE_OPEN_RETRY_LIMIT {
                            return Err(error);
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if evidence.dormant_seats == seats.len() && evidence.released_owners == seats.len()
                {
                    return Ok(evidence);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .map_err(|_| -> Box<dyn Error> {
            "timed out waiting for persisted Dormant state and released owner leases".into()
        })?;
    result
}

async fn wait_child_exit(
    child: &mut Child,
    timeout: Duration,
) -> Result<std::process::ExitStatus, Box<dyn Error>> {
    let wait_result = tokio::time::timeout(timeout, async {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok::<std::process::ExitStatus, std::io::Error>(status);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    if let Ok(result) = wait_result {
        return result.map_err(Into::into);
    }

    terminate_child_group(child.id())?;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if child.try_wait()?.is_some() {
                return Ok::<(), std::io::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| -> Box<dyn Error> { "Hull CLI did not exit after forced termination".into() })??;
    Err("Hull CLI did not exit after SIGINT; it was force-terminated".into())
}

struct ChildGuard {
    child: Child,
    cleanup_on_drop: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            cleanup_on_drop: true,
        }
    }

    fn id(&self) -> u32 {
        self.child.id()
    }

    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    fn disarm(&mut self) {
        self.cleanup_on_drop = false;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.cleanup_on_drop {
            return;
        }
        let pid = self.child.id();
        let _ = interrupt_child(pid);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_)))
                && matches!(process_group_exists(pid), Ok(false))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = terminate_child_group(pid);
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

fn read_lifecycle_evidence(
    data_dir: &Path,
    project: ProjectId,
    seats: &[SeatId],
) -> Result<LifecycleEvidence, Box<dyn Error>> {
    let database = data_dir.join("hull.sqlite");
    let project_id = project.as_uuid().to_string();
    let lifecycle_query = format!(
        "SELECT state, COUNT(*) FROM seat_lifecycle WHERE project_id='{project_id}' GROUP BY state;"
    );
    let lifecycle = sqlite_rows(&database, &lifecycle_query)?;
    let mut total = 0usize;
    let mut dormant = 0usize;
    for row in lifecycle {
        let (state, count) = row
            .split_once('|')
            .ok_or("sqlite lifecycle query returned a malformed row")?;
        let count = count.parse::<usize>()?;
        total += count;
        if state == "dormant" {
            dormant = count;
        }
    }
    let ids = seats
        .iter()
        .map(|seat| format!("'{seat}'"))
        .collect::<Vec<_>>()
        .join(",");
    let owner_query = format!(
        "SELECT COUNT(*) FROM owner_leases WHERE seat_id IN ({ids}) AND julianday(expires_at) <= julianday('now');"
    );
    let owner_rows = sqlite_rows(&database, &owner_query)?;
    let released_owners = owner_rows
        .first()
        .ok_or("sqlite owner query returned no count")?
        .parse::<usize>()?;
    if total != seats.len() {
        return Err(format!(
            "persisted lifecycle rows do not match roster: rows={total}, seats={}",
            seats.len()
        )
        .into());
    }
    Ok(LifecycleEvidence {
        dormant_seats: dormant,
        released_owners,
    })
}

fn sqlite_rows(database: &Path, query: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let output = Command::new("sqlite3")
        .args([
            "-readonly",
            "-separator",
            "|",
            database.to_str().ok_or("database path is not UTF-8")?,
            query,
        ])
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "read-only sqlite query failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .map(str::to_owned)
        .collect())
}

fn write_project_mcp_config(
    project_root: &Path,
    call_log: &Path,
    start_marker: &Path,
    exit_marker: &Path,
) -> Result<(), Box<dyn Error>> {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../mcp/tests/fixtures/server.py");
    let config = serde_json::json!({
        "mcpServers": {
            "f6-cli-fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [fixture, "stdio"],
                "env": {
                    "MCP_CALL_LOG": call_log,
                    "MCP_START_MARKER": start_marker,
                    "MCP_EXIT_MARKER": exit_marker
                }
            }
        }
    });
    fs::write(project_root.join(".mcp.json"), serde_json::to_vec(&config)?)?;
    Ok(())
}

fn process_group_exists(pid: u32) -> io::Result<bool> {
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(-(pid as libc::pid_t), 0) };
        if result == 0 {
            Ok(true)
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(false)
            } else {
                Err(error)
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Ok(false)
    }
}

fn terminate_child_group(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        // The CLI is spawned into a dedicated process group so fixture MCP children
        // receive the same forced teardown as their coordinator.
        let result = unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        if result == 0 {
            Ok(())
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "F6 production CLI lifecycle measurement requires Unix process groups",
        ))
    }
}

fn interrupt_child(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        // This PID belongs to the CLI child and receives SIGINT so its async Drain
        // can close MCP sessions before the process group is force-killed if needed.
        let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "F6 production CLI lifecycle measurement requires Unix SIGINT",
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ChildGuard, wait_child_exit};
    use std::{process::Command, time::Duration};

    #[tokio::test]
    async fn timed_out_cli_wait_force_kills_and_reaps_child() {
        let mut command = Command::new("sleep");
        command.arg("30");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().expect("sleep command should start");

        let result = wait_child_exit(&mut child, Duration::from_millis(10)).await;

        assert!(result.is_err());
        assert!(child.try_wait().expect("child should be reaped").is_some());
    }

    #[test]
    fn dropping_cli_guard_kills_and_reaps_child() {
        let mut command = Command::new("sleep");
        command.arg("30");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn().expect("sleep command should start");
        let pid = child.id();
        drop(ChildGuard::new(child));

        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        assert_eq!(result, -1, "guard should leave no running child process");
    }
}
