use super::{PROJECT_SEAT_LIMIT, RuntimeProjectData, SeatId};
use hull_runtime::McpSessionCount;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_REQUEST_BYTES: u64 = 4 * 1024;
const MAX_COHORT_SEATS: usize = 20;
const MAX_RUNTIME_EVENT_PAGES: usize = 100;
const MAX_WAIT_SECONDS: u64 = 120;
const PROOF_PROMPT: &str = "Use the available local fixture tool once, then report its result.";
const MCP_CYCLE_STAGES: [usize; 3] = [1, 20, 1];

#[derive(Default)]
struct RunState {
    prepared_seat_count: usize,
    started_seats: Vec<SeatId>,
    prepared: bool,
    start_requested: bool,
    mcp_cycle_stage: usize,
    mcp_cycle_stage_counts: Vec<usize>,
    active: usize,
    completed: usize,
    failed: usize,
    runtime_event_count_before_work: Option<usize>,
}

/// Owns the short-lived control socket attached to the already-running desktop `RuntimeHost`.
pub(crate) struct FootprintProofControl {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    socket: PathBuf,
}

impl FootprintProofControl {
    pub(crate) fn start(project: RuntimeProjectData, socket: PathBuf) -> Result<Self, String> {
        if socket.exists() {
            return Err("proof socket path already exists".to_owned());
        }
        let listener = UnixListener::bind(&socket)
            .map_err(|_| "proof control socket could not be created".to_owned())?;
        if fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).is_err() {
            let _ = fs::remove_file(&socket);
            return Err("proof control socket permissions could not be restricted".to_owned());
        }
        if listener.set_nonblocking(true).is_err() {
            let _ = fs::remove_file(&socket);
            return Err("proof control socket could not be configured".to_owned());
        }

        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let Ok(worker) = thread::Builder::new()
            .name("hull-footprint-proof".to_owned())
            .spawn(move || serve(&listener, &project, &worker_stop))
        else {
            let _ = fs::remove_file(&socket);
            return Err("proof control worker could not be started".to_owned());
        };
        Ok(Self {
            stop,
            worker: Some(worker),
            socket,
        })
    }
}

impl Drop for FootprintProofControl {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if fs::symlink_metadata(&self.socket).is_ok_and(|metadata| metadata.file_type().is_socket())
        {
            let _ = fs::remove_file(&self.socket);
        }
    }
}

fn serve(listener: &UnixListener, project: &RuntimeProjectData, stop: &Arc<AtomicBool>) {
    let state = Arc::new(Mutex::new(RunState::default()));
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let response = handle_request(stream, project, &state, stop);
                if let Err(error) = response {
                    eprintln!("Hull footprint proof request failed: {error}");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn handle_request(
    mut stream: UnixStream,
    project: &RuntimeProjectData,
    state: &Arc<Mutex<RunState>>,
    stop: &AtomicBool,
) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| "request timeout could not be set".to_owned())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| "response timeout could not be set".to_owned())?;
    let mut request_bytes = Vec::with_capacity(512);
    loop {
        let mut byte = [0_u8; 1];
        stream
            .read_exact(&mut byte)
            .map_err(|_| "request could not be read".to_owned())?;
        if byte[0] == b'\n' {
            break;
        }
        if request_bytes.len() as u64 >= MAX_REQUEST_BYTES {
            return write_response(
                &mut stream,
                &json!({"ok": false, "error": "request too large"}),
            );
        }
        request_bytes.push(byte[0]);
    }
    let request: Value = match serde_json::from_slice(&request_bytes) {
        Ok(request) => request,
        Err(_) => {
            return write_response(&mut stream, &json!({"ok": false, "error": "invalid JSON"}));
        }
    };
    let response = match request.get("command").and_then(Value::as_str) {
        Some("prepare") => {
            let count = request
                .get("seat_count")
                .and_then(Value::as_u64)
                .unwrap_or(u64::MAX);
            prepare(project, state, usize::try_from(count).unwrap_or(usize::MAX))
        }
        Some("start") => start(project, state),
        Some("start_mcp_cycle_stage") => {
            let count = request
                .get("seat_count")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or(usize::MAX);
            start_mcp_cycle_stage(project, state, count)
        }
        Some("snapshot") => snapshot(project, state),
        Some("wait_idle") => {
            let seconds = request
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .min(MAX_WAIT_SECONDS);
            wait_idle(state, stop, Duration::from_secs(seconds))
        }
        _ => Err("unsupported proof command".to_owned()),
    };
    match response {
        Ok(value) => write_response(&mut stream, &json!({"ok": true, "result": value})),
        Err(error) => write_response(&mut stream, &json!({"ok": false, "error": error})),
    }
}

fn prepare(
    project: &RuntimeProjectData,
    state: &Arc<Mutex<RunState>>,
    count: usize,
) -> Result<Value, String> {
    if count > MAX_COHORT_SEATS {
        return Err("seat_count must be between 0 and 20".to_owned());
    }
    {
        let current = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if current.prepared || current.start_requested {
            return Err("proof cohort has already been prepared".to_owned());
        }
    }
    let existing = project
        .executor
        .block_on(
            project
                .runtime
                .seat_view_snapshot(project.project, PROJECT_SEAT_LIMIT),
        )
        .map_err(|_| "project seat snapshot is unavailable".to_owned())?;
    if existing.seats.len().saturating_add(count) > PROJECT_SEAT_LIMIT {
        return Err("project seat limit would be exceeded".to_owned());
    }
    let runtime_event_count_before_work = count_runtime_events(project)?;
    let mut current = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    current.prepared_seat_count = count;
    current.started_seats.clear();
    current.mcp_cycle_stage = 0;
    current.mcp_cycle_stage_counts.clear();
    current.start_requested = false;
    current.prepared = true;
    current.runtime_event_count_before_work = Some(runtime_event_count_before_work);
    Ok(json!({"cohort_seats": count, "project_ready": true}))
}

fn start(project: &RuntimeProjectData, state: &Arc<Mutex<RunState>>) -> Result<Value, String> {
    let seat_count = {
        let mut current = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if current.start_requested || current.mcp_cycle_stage > 0 {
            return Err("proof work has already been started".to_owned());
        }
        if !current.prepared {
            return Err("prepare the proof cohort before starting work".to_owned());
        }
        current.start_requested = true;
        current.prepared_seat_count
    };
    if seat_count == 0 {
        return Ok(json!({"started": 0}));
    }
    start_work_batch(project, state, seat_count, seat_count)
}

fn start_mcp_cycle_stage(
    project: &RuntimeProjectData,
    state: &Arc<Mutex<RunState>>,
    seat_count: usize,
) -> Result<Value, String> {
    let (stage_index, expected) = {
        let current = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        next_mcp_cycle_stage(&current, seat_count)?
    };
    let result = start_work_batch(project, state, seat_count, expected)?;
    let mut current = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    current.mcp_cycle_stage += 1;
    current.mcp_cycle_stage_counts.push(seat_count);
    Ok(json!({
        "stage": stage_index + 1,
        "stage_seats": seat_count,
        "started": &result["started"],
        "mcp_cycle_stages_started": &current.mcp_cycle_stage_counts,
    }))
}

fn next_mcp_cycle_stage(current: &RunState, seat_count: usize) -> Result<(usize, usize), String> {
    if !current.prepared || current.prepared_seat_count != MAX_COHORT_SEATS {
        return Err("prepare a 20-seat cohort before the MCP cycle".to_owned());
    }
    if !current.start_requested {
        return Err("start the 20-seat cohort before the MCP cycle".to_owned());
    }
    if current.failed != 0 {
        return Err("failed proof work prevents the MCP cycle".to_owned());
    }
    if current.active != 0 {
        return Err("wait for the current MCP cycle stage to become idle".to_owned());
    }
    if current.mcp_cycle_stage == 0 && current.completed != MAX_COHORT_SEATS {
        return Err("complete the 20-seat cohort before the MCP cycle".to_owned());
    }
    let Some(expected) = MCP_CYCLE_STAGES.get(current.mcp_cycle_stage).copied() else {
        return Err("the MCP cycle has already completed".to_owned());
    };
    if seat_count != expected {
        return Err(format!(
            "MCP cycle stage {} requires {expected} active seat(s)",
            current.mcp_cycle_stage + 1
        ));
    }
    Ok((current.mcp_cycle_stage, expected))
}

fn start_work_batch(
    project: &RuntimeProjectData,
    state: &Arc<Mutex<RunState>>,
    seat_count: usize,
    required_unique_seats: usize,
) -> Result<Value, String> {
    let mut stage_seats = Vec::with_capacity(seat_count);
    for _ in 0..seat_count {
        let candidate = SeatId::new();
        let plan =
            super::new_work::automatic_work_start_plan(project.project, candidate, PROOF_PROMPT)
                .ok_or_else(|| "normal New Work plan could not be prepared".to_owned())?;
        let started = project
            .executor
            .block_on(project.start_work_with_progress(plan, None))
            .map_err(|error| {
                error.report(project.project);
                "normal New Work orchestration stopped".to_owned()
            })?;
        {
            let mut current = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            current.active += 1;
            if !current.started_seats.contains(&started.owner) {
                current.started_seats.push(started.owner);
            }
            if !stage_seats.contains(&started.owner) {
                stage_seats.push(started.owner);
            }
        }
        let completion = started.completion;
        let state = Arc::clone(state);
        project.executor.spawn(async move {
            let success = matches!(completion.await, Ok(Ok(_)));
            let mut current = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            current.active = current.active.saturating_sub(1);
            if success {
                current.completed += 1;
            } else {
                current.failed += 1;
            }
        });
    }
    let current = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stage_seats.len() != required_unique_seats {
        return Err(
            "normal New Work reused a seat before reaching the requested stage size".into(),
        );
    }
    Ok(json!({
        "started": seat_count,
        "stage_seats": stage_seats.len(),
        "cohort_seats": current.started_seats.len(),
    }))
}

fn snapshot(project: &RuntimeProjectData, state: &Arc<Mutex<RunState>>) -> Result<Value, String> {
    let counts: Vec<McpSessionCount> = project
        .executor
        .block_on(project.runtime.mcp_session_counts())
        .map_err(|_| "host MCP session snapshot is unavailable".to_owned())?;
    let runtime_event_count = count_runtime_events(project)?;
    let current = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sessions = counts
        .into_iter()
        .map(|count| json!({"opaque_pooling_key_id": count.id, "open_transports": count.open_transports}))
        .collect::<Vec<_>>();
    let open_transports = sessions
        .iter()
        .filter_map(|session| session.get("open_transports").and_then(Value::as_u64))
        .sum::<u64>();
    Ok(json!({
        "local_mcp_transport_snapshot": {
            "metric": "local_open_mcp_transports_at_snapshot_time",
            "sessions_by_opaque_pooling_key": sessions,
            "open_transports_total": open_transports,
        },
        "runtime_event_counts": {
            "project_events_total": runtime_event_count,
            "events_since_cohort_preparation": current.runtime_event_count_before_work
                .map(|baseline| runtime_event_count.saturating_sub(baseline)),
        },
        "proof_work": {
            "cohort_seats": current.started_seats.len(),
            "active_work": current.active,
            "completed_work": current.completed,
            "failed_work": current.failed,
            "mcp_cycle_stages_started": &current.mcp_cycle_stage_counts,
        },
    }))
}

fn count_runtime_events(project: &RuntimeProjectData) -> Result<usize, String> {
    let mut cursor = hull_core::EventCursor::ZERO;
    let mut total = 0_usize;
    for page_index in 0..=MAX_RUNTIME_EVENT_PAGES {
        let page = project
            .executor
            .block_on(project.runtime.events_after(project.project, cursor))
            .map_err(|_| "Runtime project event count is unavailable".to_owned())?;
        if page.events.is_empty() {
            return Ok(total);
        }
        if page_index == MAX_RUNTIME_EVENT_PAGES {
            return Err("Runtime project event count exceeded the proof bound".to_owned());
        }
        total = total.saturating_add(page.events.len());
        if page.next_cursor <= cursor {
            return Err("Runtime project event cursor did not advance".to_owned());
        }
        cursor = page.next_cursor;
    }
    Err("Runtime project event count exceeded the proof bound".to_owned())
}

fn wait_idle(
    state: &Arc<Mutex<RunState>>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Acquire) {
            return Err("proof control is shutting down".to_owned());
        }
        let current = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if current.active == 0 {
            return Ok(json!({
                "active_work": 0,
                "completed_work": current.completed,
                "failed_work": current.failed,
            }));
        }
        if Instant::now() >= deadline {
            return Err("proof work did not reach idle before the timeout".to_owned());
        }
        drop(current);
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
#[path = "footprint_proof/tests.rs"]
mod tests;

fn write_response(stream: &mut UnixStream, response: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(response)
        .map_err(|_| "proof response could not be encoded".to_owned())?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .map_err(|_| "proof response could not be sent".to_owned())
}
