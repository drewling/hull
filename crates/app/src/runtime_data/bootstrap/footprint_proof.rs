use super::{
    CommandId, PROJECT_SEAT_LIMIT, RuntimeCommand, RuntimeProjectData, SeatId, SeatMessageResult,
};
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

#[derive(Default)]
struct RunState {
    prepared_seats: Vec<SeatId>,
    prepared: bool,
    start_requested: bool,
    active: usize,
    completed: usize,
    failed: usize,
    runtime_event_count_before_work: Option<usize>,
}

/// Owns the short-lived control socket attached to the already-running desktop RuntimeHost.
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
        let worker = match thread::Builder::new()
            .name("hull-footprint-proof".to_owned())
            .spawn(move || serve(listener, project, worker_stop))
        {
            Ok(worker) => worker,
            Err(_) => {
                let _ = fs::remove_file(&socket);
                return Err("proof control worker could not be started".to_owned());
            }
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

fn serve(listener: UnixListener, project: RuntimeProjectData, stop: Arc<AtomicBool>) {
    let state = Arc::new(Mutex::new(RunState::default()));
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let response = handle_request(stream, &project, &state);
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
                json!({"ok": false, "error": "request too large"}),
            );
        }
        request_bytes.push(byte[0]);
    }
    let request: Value = match serde_json::from_slice(&request_bytes) {
        Ok(request) => request,
        Err(_) => {
            return write_response(&mut stream, json!({"ok": false, "error": "invalid JSON"}));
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
        Some("snapshot") => snapshot(project, state),
        Some("wait_idle") => {
            let seconds = request
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .min(MAX_WAIT_SECONDS);
            wait_idle(state, Duration::from_secs(seconds))
        }
        _ => Err("unsupported proof command".to_owned()),
    };
    match response {
        Ok(value) => write_response(&mut stream, json!({"ok": true, "result": value})),
        Err(error) => write_response(&mut stream, json!({"ok": false, "error": error})),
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
    let mut seats = Vec::with_capacity(count);
    for index in 0..count {
        let seat = SeatId::new();
        project
            .executor
            .block_on(project.runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: project.project,
                seat,
                name: format!("Footprint cohort {}", index + 1),
                role: "Builder".to_owned(),
            }))
            .map_err(|_| "proof seat could not be created".to_owned())?;
        seats.push(seat);
    }
    let runtime_event_count_before_work = count_runtime_events(project)?;
    let mut current = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    current.prepared_seats = seats;
    current.prepared = true;
    current.runtime_event_count_before_work = Some(runtime_event_count_before_work);
    Ok(json!({"cohort_seats": count, "project_ready": true}))
}

fn start(project: &RuntimeProjectData, state: &Arc<Mutex<RunState>>) -> Result<Value, String> {
    let seats = {
        let mut current = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if current.start_requested {
            return Err("proof work has already been started".to_owned());
        }
        if !current.prepared {
            return Err("prepare the proof cohort before starting work".to_owned());
        }
        current.start_requested = true;
        current.prepared_seats.clone()
    };
    if seats.is_empty() {
        return Ok(json!({"started": 0}));
    }
    let snapshot = project
        .executor
        .block_on(
            project
                .runtime
                .seat_view_snapshot(project.project, PROJECT_SEAT_LIMIT),
        )
        .map_err(|_| "project seat snapshot is unavailable".to_owned())?;
    for seat_id in &seats {
        let seat = snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == *seat_id)
            .cloned()
            .ok_or_else(|| "a proof cohort seat is missing".to_owned())?;
        let started = match project
            .executor
            .block_on(project.start_seat_work(seat, PROOF_PROMPT.to_owned(), None))
            .map_err(|_| "normal New Work orchestration stopped".to_owned())?
        {
            SeatMessageResult::Started(started) => started,
            SeatMessageResult::Compacted
            | SeatMessageResult::Held
            | SeatMessageResult::LocalNotice(_) => {
                return Err("normal New Work orchestration did not start the request".to_owned());
            }
        };
        {
            let mut current = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            current.active += 1;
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
    Ok(json!({"started": seats.len()}))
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
            "cohort_seats": current.prepared_seats.len(),
            "active_work": current.active,
            "completed_work": current.completed,
            "failed_work": current.failed,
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

fn wait_idle(state: &Arc<Mutex<RunState>>, timeout: Duration) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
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

fn write_response(stream: &mut UnixStream, response: Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(&response)
        .map_err(|_| "proof response could not be encoded".to_owned())?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .map_err(|_| "proof response could not be sent".to_owned())
}
