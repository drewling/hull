use hull_core::{
    Actor, CommandId, ContentHash, DeliveryGuardState, ExecutionState, Generation, ProjectId,
    QuiescenceState, SeatId, TerminalSessionId, ViewAvailability,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const OUTPUT_CAPACITY: usize = 4 * 1024 * 1024;
const CHUNK_SIZE: usize = 16 * 1024;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const INPUT_HISTORY: usize = 64;
const START_RECEIPT_CAPACITY: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StartTerminalInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
    pub configuration: ContentHash,
    pub size: TerminalSize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StopTerminalInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub session: TerminalSessionId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub rows: u16,
    pub columns: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalCursor {
    pub session: TerminalSessionId,
    pub after_sequence: u64,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalOutputChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalOutputPage {
    pub session: TerminalSessionId,
    pub chunks: Vec<TerminalOutputChunk>,
    pub next: TerminalCursor,
    pub gap: bool,
    pub ended: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TerminalInputOutcome {
    Written { accepted_bytes: usize },
    Duplicate,
    Uncertain { accepted_bytes: usize },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalSessionInfo {
    pub session: TerminalSessionId,
    pub first_sequence: u64,
    pub live: bool,
    pub ended: bool,
    pub cleanup_uncertain: bool,
}

#[derive(Clone)]
struct Program {
    root: PathBuf,
    executable: PathBuf,
    args: Vec<String>,
}

struct InputState {
    control_revision: Option<u64>,
    history: VecDeque<CachedInput>,
}

struct CachedInput {
    sequence: u64,
    digest: ContentHash,
}

struct OutputState {
    chunks: VecDeque<TerminalOutputChunk>,
    bytes: usize,
    next_sequence: u64,
    ended: bool,
    cleanup_uncertain: bool,
}

struct Session {
    id: TerminalSessionId,
    generation: Option<Generation>,
    master: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    process_group: Option<i32>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn portable_pty::Child + Send>>,
    output: Arc<Mutex<OutputState>>,
    inputs: Mutex<InputState>,
    reader: Mutex<Option<thread::JoinHandle<()>>>,
}

#[derive(Default)]
pub(super) struct TerminalRuntime {
    programs: Mutex<HashMap<(ProjectId, ContentHash), Program>>,
    sessions: Mutex<HashMap<(ProjectId, SeatId), Arc<Session>>>,
    start_receipts: Mutex<HashMap<CommandId, (ContentHash, TerminalSessionId)>>,
    start_receipt_order: Mutex<VecDeque<CommandId>>,
    session_gate: Mutex<()>,
}

impl TerminalRuntime {
    pub(super) fn register_configuration(
        &self,
        project: ProjectId,
        root: &Path,
        executable: &Path,
        args: Vec<String>,
    ) -> Result<ContentHash, ()> {
        let root = fs::canonicalize(root).map_err(|_| ())?;
        let executable = fs::canonicalize(executable).map_err(|_| ())?;
        if !root.is_dir() || !executable.is_file() {
            return Err(());
        }
        let bytes = serde_json::to_vec(&(
            root.to_string_lossy().as_ref(),
            executable.to_string_lossy().as_ref(),
            &args,
        ))
        .map_err(|_| ())?;
        let hash = ContentHash::sha256(&bytes);
        self.programs.lock().map_err(|_| ())?.insert(
            (project, hash.clone()),
            Program {
                root,
                executable,
                args,
            },
        );
        Ok(hash)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn start(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        configuration: &ContentHash,
        size: TerminalSize,
    ) -> Result<TerminalSessionInfo, ()> {
        let _session_gate = self.session_gate.lock().map_err(|_| ())?;
        validate_size(size)?;
        let command_hash = ContentHash::sha256(
            &serde_json::to_vec(&(project, seat, generation, configuration, size))
                .map_err(|_| ())?,
        );
        if let Some((prior_hash, session)) = self
            .start_receipts
            .lock()
            .map_err(|_| ())?
            .get(&command_id)
            .cloned()
        {
            if prior_hash != command_hash {
                return Err(());
            }
            return self.info(project, seat, session);
        }
        let program = self
            .programs
            .lock()
            .map_err(|_| ())?
            .get(&(project, configuration.clone()))
            .cloned()
            .ok_or(())?;
        let key = (project, seat);
        let existing = { self.sessions.lock().map_err(|_| ())?.get(&key).cloned() };
        if let Some(existing) = existing
            && ((existing.generation == generation && !session_info(&existing)?.ended)
                || !self.retire(&key, &existing)?)
        {
            return Err(());
        }
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: size.rows,
                cols: size.columns,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| ())?;
        let mut command = CommandBuilder::new(program.executable);
        command.args(program.args);
        command.cwd(program.root);
        command.env_clear();
        command.env("TERM", "xterm-256color");
        #[cfg(unix)]
        command.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        let mut child = pair.slave.spawn_command(command).map_err(|_| ())?;
        let process_group = safe_process_group(pair.master.process_group_leader());
        drop(pair.slave);
        let Ok(reader) = pair.master.try_clone_reader() else {
            terminate_spawned(child.as_mut(), process_group);
            return Err(());
        };
        let Ok(writer) = pair.master.take_writer() else {
            terminate_spawned(child.as_mut(), process_group);
            return Err(());
        };
        #[cfg(unix)]
        {
            let nonblocking = pair.master.as_raw_fd().ok_or(());
            let nonblocking = nonblocking.and_then(|fd| set_nonblocking(fd).map_err(|_| ()));
            if nonblocking.is_err() {
                terminate_spawned(child.as_mut(), process_group);
                return Err(());
            }
        }
        let id = TerminalSessionId::new();
        let output = Arc::new(Mutex::new(OutputState {
            chunks: VecDeque::new(),
            bytes: 0,
            next_sequence: 1,
            ended: false,
            cleanup_uncertain: false,
        }));
        let reader_output = output.clone();
        let Ok(reader_thread) = thread::Builder::new()
            .name("hull-terminal-reader".into())
            .spawn(move || read_output(reader, reader_output))
        else {
            terminate_spawned(child.as_mut(), process_group);
            return Err(());
        };
        let session = Arc::new(Session {
            id,
            generation,
            master: Mutex::new(pair.master),
            process_group,
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            output,
            inputs: Mutex::new(InputState {
                control_revision: None,
                history: VecDeque::new(),
            }),
            reader: Mutex::new(Some(reader_thread)),
        });
        self.sessions
            .lock()
            .map_err(|_| ())?
            .insert(key, session.clone());
        self.record_start_receipt(command_id, command_hash, id)?;
        session_info(&session)
    }

    fn record_start_receipt(
        &self,
        command_id: CommandId,
        command_hash: ContentHash,
        session: TerminalSessionId,
    ) -> Result<(), ()> {
        let mut receipts = self.start_receipts.lock().map_err(|_| ())?;
        let mut order = self.start_receipt_order.lock().map_err(|_| ())?;
        if !receipts.contains_key(&command_id) {
            order.push_back(command_id);
        }
        receipts.insert(command_id, (command_hash, session));
        while order.len() > START_RECEIPT_CAPACITY {
            if let Some(oldest) = order.pop_front() {
                receipts.remove(&oldest);
            }
        }
        Ok(())
    }

    pub(super) fn current(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<TerminalSessionInfo>, ()> {
        self.sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .map(|session| session_info(&session))
            .transpose()
    }

    pub(super) fn output(
        &self,
        project: ProjectId,
        seat: SeatId,
        cursor: TerminalCursor,
        max_bytes: usize,
    ) -> Result<TerminalOutputPage, ()> {
        if !(1..=256 * 1024).contains(&max_bytes) {
            return Err(());
        }
        let session = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .ok_or(())?;
        if session.id != cursor.session {
            return Err(());
        }
        let output = session.output.lock().map_err(|_| ())?;
        let first = output
            .chunks
            .front()
            .map_or(output.next_sequence, |chunk| chunk.sequence);
        let latest = output.next_sequence.saturating_sub(1);
        if cursor.after_sequence > latest {
            return Err(());
        }
        let gap = cursor.after_sequence.saturating_add(1) < first;
        let after = if gap {
            first.saturating_sub(1)
        } else {
            cursor.after_sequence
        };
        let mut chunks = Vec::new();
        let mut total = 0;
        for chunk in output.chunks.iter().filter(|chunk| chunk.sequence > after) {
            // A page may exceed a tiny requested budget by one chunk, but its cursor always moves.
            if !chunks.is_empty() && total + chunk.bytes.len() > max_bytes {
                break;
            }
            total += chunk.bytes.len();
            chunks.push(chunk.clone());
        }
        let after_sequence = chunks.last().map_or(after, |chunk| chunk.sequence);
        Ok(TerminalOutputPage {
            session: session.id,
            chunks,
            next: TerminalCursor {
                session: session.id,
                after_sequence,
            },
            gap,
            ended: output.ended,
        })
    }

    pub(super) fn resize(
        &self,
        project: ProjectId,
        seat: SeatId,
        id: TerminalSessionId,
        size: TerminalSize,
    ) -> Result<(), ()> {
        let _session_gate = self.session_gate.lock().map_err(|_| ())?;
        validate_size(size)?;
        let session = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .ok_or(())?;
        if session.id != id {
            return Err(());
        }
        if session.output.lock().map_err(|_| ())?.ended {
            return Err(());
        }
        session
            .master
            .lock()
            .map_err(|_| ())?
            .resize(PtySize {
                rows: size.rows,
                cols: size.columns,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_input(
        &self,
        project: ProjectId,
        seat: SeatId,
        generation: Option<Generation>,
        control_revision: u64,
        id: TerminalSessionId,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<TerminalInputOutcome, ()> {
        if bytes.is_empty() || bytes.len() > MAX_INPUT_BYTES {
            return Err(());
        }
        let session = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .ok_or(())?;
        if session.id != id || session.generation != generation {
            return Err(());
        }
        if session.output.lock().map_err(|_| ())?.ended {
            return Err(());
        }
        let digest = ContentHash::sha256(bytes);
        let mut inputs = session.inputs.lock().map_err(|_| ())?;
        if inputs.control_revision != Some(control_revision) {
            inputs.control_revision = Some(control_revision);
            inputs.history.clear();
        }
        if let Some(cached) = inputs
            .history
            .iter()
            .find(|cached| cached.sequence == sequence)
        {
            return if cached.digest == digest {
                Ok(TerminalInputOutcome::Duplicate)
            } else {
                Err(())
            };
        }
        let next = inputs
            .history
            .back()
            .map_or(Some(1), |cached| cached.sequence.checked_add(1))
            .ok_or(())?;
        if sequence != next {
            return Err(());
        }
        let outcome = match session.writer.lock().map_err(|_| ())?.write(bytes) {
            Ok(accepted) if accepted == bytes.len() => TerminalInputOutcome::Written {
                accepted_bytes: accepted,
            },
            Ok(accepted) => TerminalInputOutcome::Uncertain {
                accepted_bytes: accepted,
            },
            Err(_) => TerminalInputOutcome::Uncertain { accepted_bytes: 0 },
        };
        inputs.history.push_back(CachedInput { sequence, digest });
        while inputs.history.len() > INPUT_HISTORY {
            inputs.history.pop_front();
        }
        Ok(outcome)
    }

    pub(super) fn stop(
        &self,
        project: ProjectId,
        seat: SeatId,
        id: TerminalSessionId,
    ) -> Result<TerminalSessionInfo, ()> {
        let _session_gate = self.session_gate.lock().map_err(|_| ())?;
        let session = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .ok_or(())?;
        if session.id != id {
            return Err(());
        }
        let clean = terminate(&session)?;
        let mut output = session.output.lock().map_err(|_| ())?;
        output.ended = true;
        output.cleanup_uncertain = !clean;
        drop(output);
        session_info(&session)
    }

    pub(super) fn shutdown(&self) -> Result<(), ()> {
        let _session_gate = self.session_gate.lock().map_err(|_| ())?;
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .iter()
            .map(|(key, session)| (*key, session.clone()))
            .collect::<Vec<_>>();
        for (_, session) in &sessions {
            let clean = terminate(session)?;
            {
                let mut output = session.output.lock().map_err(|_| ())?;
                output.ended = true;
                output.cleanup_uncertain = !clean;
            }
            if !clean {
                return Err(());
            }
        }
        for _ in 0..100 {
            if sessions.iter().all(|(_, session)| {
                session
                    .reader
                    .lock()
                    .ok()
                    .and_then(|reader| reader.as_ref().map(thread::JoinHandle::is_finished))
                    .unwrap_or(false)
            }) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if sessions.iter().any(|(_, session)| {
            !session
                .reader
                .lock()
                .ok()
                .and_then(|reader| reader.as_ref().map(thread::JoinHandle::is_finished))
                .unwrap_or(false)
        }) {
            for (_, session) in &sessions {
                if let Ok(mut output) = session.output.lock() {
                    output.cleanup_uncertain = true;
                }
            }
            return Err(());
        }
        for (key, _) in &sessions {
            self.sessions.lock().map_err(|_| ())?.remove(key);
        }
        for (_, session) in sessions {
            session
                .reader
                .lock()
                .map_err(|_| ())?
                .take()
                .ok_or(())?
                .join()
                .map_err(|_| ())?;
        }
        Ok(())
    }

    fn retire(&self, key: &(ProjectId, SeatId), session: &Arc<Session>) -> Result<bool, ()> {
        let clean = terminate(session)?;
        if let Ok(mut output) = session.output.lock() {
            output.ended = true;
            output.cleanup_uncertain = !clean;
        }
        if !clean {
            return Ok(false);
        }
        for _ in 0..100 {
            if session
                .reader
                .lock()
                .map_err(|_| ())?
                .as_ref()
                .is_some_and(thread::JoinHandle::is_finished)
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let reader = session.reader.lock().map_err(|_| ())?.take().ok_or(())?;
        if !reader.is_finished() {
            *session.reader.lock().map_err(|_| ())? = Some(reader);
            if let Ok(mut output) = session.output.lock() {
                output.cleanup_uncertain = true;
            }
            return Ok(false);
        }
        let removed = self.sessions.lock().map_err(|_| ())?.remove(key);
        if removed.is_none() {
            return Err(());
        }
        reader.join().map_err(|_| ())?;
        Ok(true)
    }

    fn info(
        &self,
        project: ProjectId,
        seat: SeatId,
        id: TerminalSessionId,
    ) -> Result<TerminalSessionInfo, ()> {
        let session = self
            .sessions
            .lock()
            .map_err(|_| ())?
            .get(&(project, seat))
            .cloned()
            .ok_or(())?;
        if session.id != id {
            return Err(());
        }
        session_info(&session)
    }
}

impl crate::Runtime {
    pub(super) async fn shutdown_terminals(&self) -> Result<(), crate::RuntimeError> {
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .shutdown()
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    /// Registers a host-owned executable, argument list, and canonical project root for future
    /// explicit terminal starts. This does not launch a process.
    ///
    /// # Errors
    /// Returns an error if the Runtime is shutting down, the paths cannot be canonicalized, or the
    /// root/executable are not a directory/file.
    pub async fn register_terminal_configuration(
        &self,
        project: ProjectId,
        root: PathBuf,
        executable: PathBuf,
        args: Vec<String>,
    ) -> Result<ContentHash, crate::RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .register_configuration(project, &root, &executable, args)
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    /// Reads the current terminal session without starting or changing it.
    ///
    /// # Errors
    /// Returns an error if the Runtime is shutting down or session state is poisoned.
    pub async fn terminal_session(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<TerminalSessionInfo>, crate::RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .current(project, seat)
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    /// Reads a bounded output page for the specified session cursor.
    ///
    /// # Errors
    /// Returns an error for a stale/cross-session cursor, an invalid page bound, or Runtime
    /// shutdown.
    pub async fn terminal_output(
        &self,
        project: ProjectId,
        seat: SeatId,
        cursor: TerminalCursor,
        max_bytes: usize,
    ) -> Result<TerminalOutputPage, crate::RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .output(project, seat, cursor, max_bytes)
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    /// Sends one bounded input operation through a currently valid human control lease.
    ///
    /// # Errors
    /// Returns an error if the queue is saturated, the lease/session/sequence is stale, or the
    /// Runtime is shutting down.
    pub async fn write_terminal_input(
        &self,
        lease: &crate::ControlLease,
        session: TerminalSessionId,
        input_sequence: u64,
        bytes: Vec<u8>,
    ) -> Result<TerminalInputOutcome, crate::RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let _queue_slot = self
            .inner
            .terminal_input_queue
            .try_acquire()
            .map_err(|_| crate::RuntimeError::TerminalRejected)?;
        let _gate = self.inner.terminal_input_gate.lock().await;
        let (project, seat, generation, revision) = (
            lease.project(),
            lease.seat(),
            lease.generation(),
            lease.control_revision(),
        );
        if !lease.valid_for_terminal(self, project, seat, generation) {
            return Err(crate::RuntimeError::TerminalRejected);
        }
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .write_input(
                    project,
                    seat,
                    generation,
                    revision,
                    session,
                    input_sequence,
                    &bytes,
                )
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    /// Resizes the specified live terminal session.
    ///
    /// # Errors
    /// Returns an error for an invalid size or stale/ended session, or while Runtime is shutting
    /// down.
    pub async fn resize_terminal(
        &self,
        project: ProjectId,
        seat: SeatId,
        session: TerminalSessionId,
        size: TerminalSize,
    ) -> Result<(), crate::RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let terminals = self.inner.terminals.clone();
        self.blocking_call(move || {
            terminals
                .resize(project, seat, session, size)
                .map_err(|()| crate::RuntimeError::TerminalRejected)
        })
        .await
    }

    pub(super) async fn start_terminal(
        &self,
        input: StartTerminalInput,
    ) -> Result<crate::CommandReceipt, crate::RuntimeError> {
        let _gate = self.inner.terminal_input_gate.lock().await;
        if input.actor != Actor::User {
            return Err(crate::RuntimeError::TerminalRejected);
        }
        let snapshot = self.seat_view_snapshot(input.project, 1000).await?;
        let view = snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == input.seat)
            .ok_or(crate::RuntimeError::TerminalRejected)?;
        let ViewAvailability::Available(generation) = view.generation else {
            return Err(crate::RuntimeError::TerminalRejected);
        };
        let ViewAvailability::Available(revision) = view.delivery.control_revision else {
            return Err(crate::RuntimeError::TerminalRejected);
        };
        if generation != input.expected_generation
            || revision != input.expected_control_revision
            || view.delivery.effective_guard != DeliveryGuardState::Protected
            || view.delivery.execution != ExecutionState::Idle
            || view.delivery.quiescence != QuiescenceState::Quiescent
        {
            return Err(crate::RuntimeError::TerminalRejected);
        }
        let terminals = self.inner.terminals.clone();
        let command_id = input.command_id;
        self.blocking_call(move || {
            terminals
                .start(
                    command_id,
                    input.project,
                    input.seat,
                    input.expected_generation,
                    &input.configuration,
                    input.size,
                )
                .map_err(|()| crate::RuntimeError::TerminalRejected)?;
            Ok(crate::CommandReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: None,
                queue_item: None,
            })
        })
        .await
    }

    pub(super) async fn stop_terminal(
        &self,
        input: StopTerminalInput,
    ) -> Result<crate::CommandReceipt, crate::RuntimeError> {
        let _gate = self.inner.terminal_input_gate.lock().await;
        if input.actor != Actor::User {
            return Err(crate::RuntimeError::TerminalRejected);
        }
        let snapshot = self.seat_view_snapshot(input.project, 1000).await?;
        let view = snapshot
            .seats
            .iter()
            .find(|seat| seat.seat == input.seat)
            .ok_or(crate::RuntimeError::TerminalRejected)?;
        let ViewAvailability::Available(generation) = view.generation else {
            return Err(crate::RuntimeError::TerminalRejected);
        };
        let ViewAvailability::Available(revision) = view.delivery.control_revision else {
            return Err(crate::RuntimeError::TerminalRejected);
        };
        if generation != input.expected_generation || revision != input.expected_control_revision {
            return Err(crate::RuntimeError::TerminalRejected);
        }
        let terminals = self.inner.terminals.clone();
        let command_id = input.command_id;
        self.blocking_call(move || {
            terminals
                .stop(input.project, input.seat, input.session)
                .map_err(|()| crate::RuntimeError::TerminalRejected)?;
            Ok(crate::CommandReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: None,
                queue_item: None,
            })
        })
        .await
    }
}

fn read_output(mut reader: Box<dyn Read + Send>, output: Arc<Mutex<OutputState>>) {
    let mut buffer = vec![0; CHUNK_SIZE];
    loop {
        match reader.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let Ok(mut state) = output.lock() else { break };
                let sequence = state.next_sequence;
                let Some(next) = sequence.checked_add(1) else {
                    state.ended = true;
                    state.cleanup_uncertain = true;
                    break;
                };
                state.next_sequence = next;
                let bytes = buffer[..count].to_vec();
                state.bytes += bytes.len();
                state
                    .chunks
                    .push_back(TerminalOutputChunk { sequence, bytes });
                while state.bytes > OUTPUT_CAPACITY {
                    if let Some(chunk) = state.chunks.pop_front() {
                        state.bytes -= chunk.bytes.len();
                    } else {
                        break;
                    }
                }
            }
        }
    }
    if let Ok(mut state) = output.lock() {
        state.ended = true;
    }
    drop(output);
}

#[cfg(unix)]
fn set_nonblocking(fd: std::os::fd::RawFd) -> Result<(), std::io::Error> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn terminate_spawned(child: &mut dyn portable_pty::Child, process_group: Option<i32>) {
    #[cfg(unix)]
    if let Some(group) = safe_process_group(process_group) {
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn terminate(session: &Session) -> Result<bool, ()> {
    let group_stopped = {
        #[cfg(unix)]
        {
            safe_process_group(session.process_group).is_some_and(|group| {
                let result = unsafe { libc::kill(-group, libc::SIGKILL) };
                result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            })
        }
        #[cfg(not(unix))]
        {
            false
        }
    };
    let mut child = session.child.lock().map_err(|_| ())?;
    let exited = child.try_wait().map_err(|_| ())?.is_some();
    let killed = exited || child.kill().is_ok();
    let reaped = child.wait().is_ok();
    Ok(group_stopped && killed && reaped)
}

fn safe_process_group(process_group: Option<i32>) -> Option<i32> {
    process_group.filter(|group| *group > 1)
}

fn validate_size(size: TerminalSize) -> Result<(), ()> {
    if (1..=1000).contains(&size.rows) && (1..=1000).contains(&size.columns) {
        Ok(())
    } else {
        Err(())
    }
}

fn session_info(session: &Session) -> Result<TerminalSessionInfo, ()> {
    let output = session.output.lock().map_err(|_| ())?;
    Ok(TerminalSessionInfo {
        session: session.id,
        first_sequence: output
            .chunks
            .front()
            .map_or(output.next_sequence, |chunk| chunk.sequence),
        live: !output.ended,
        ended: output.ended,
        cleanup_uncertain: output.cleanup_uncertain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Cursor,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn output_ring_bounds_retention_after_reader_overflow() {
        let output = Arc::new(Mutex::new(OutputState {
            chunks: VecDeque::new(),
            bytes: 0,
            next_sequence: 1,
            ended: false,
            cleanup_uncertain: false,
        }));
        let bytes = vec![b'x'; OUTPUT_CAPACITY + CHUNK_SIZE * 2];
        read_output(Box::new(Cursor::new(bytes)), output.clone());

        let state = output.lock().unwrap();
        assert!(state.bytes <= OUTPUT_CAPACITY);
        assert!(state.chunks.front().unwrap().sequence > 1);
        assert!(state.ended);
    }

    #[test]
    fn start_receipts_remain_bounded() {
        let runtime = TerminalRuntime::default();
        for _ in 0..START_RECEIPT_CAPACITY + 7 {
            runtime
                .record_start_receipt(
                    CommandId::new(),
                    ContentHash::sha256(b"start"),
                    TerminalSessionId::new(),
                )
                .unwrap();
        }
        assert_eq!(
            runtime.start_receipts.lock().unwrap().len(),
            START_RECEIPT_CAPACITY
        );
        assert_eq!(
            runtime.start_receipt_order.lock().unwrap().len(),
            START_RECEIPT_CAPACITY
        );
    }

    #[test]
    fn pty_child_receives_only_the_runtime_environment_allowlist() {
        let root = tempfile::tempdir().unwrap();
        let runtime = TerminalRuntime::default();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let configuration = runtime
            .register_configuration(
                project,
                root.path(),
                Path::new("/bin/sh"),
                vec!["-c".into(), "env; sleep 30".into()],
            )
            .unwrap();
        let info = runtime
            .start(
                CommandId::new(),
                project,
                seat,
                None,
                &configuration,
                TerminalSize {
                    rows: 24,
                    columns: 80,
                },
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut collected = Vec::new();
        while Instant::now() < deadline {
            let page = runtime
                .output(
                    project,
                    seat,
                    TerminalCursor {
                        session: info.session,
                        after_sequence: 0,
                    },
                    4096,
                )
                .unwrap();
            collected.extend(page.chunks.into_iter().flat_map(|chunk| chunk.bytes));
            if String::from_utf8_lossy(&collected).contains("TERM=") {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let env = String::from_utf8_lossy(&collected);
        assert!(env.contains("TERM=xterm-256color"), "missing TERM: {env:?}");
        #[cfg(unix)]
        assert!(
            env.contains("PATH=/usr/bin:/bin:/usr/sbin:/sbin"),
            "missing PATH: {env:?}"
        );
        assert!(!env.contains("HOME="), "unexpected inherited HOME: {env:?}");
        assert!(
            !env.contains("SECRET"),
            "unexpected inherited secret: {env:?}"
        );
        runtime.shutdown().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saturated_pty_input_does_not_block_stop() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Arc::new(TerminalRuntime::default());
        let project = ProjectId::new();
        let seat = SeatId::new();
        let configuration = runtime
            .register_configuration(
                project,
                root.path(),
                Path::new("/bin/sh"),
                vec!["-c".into(), "sleep 30".into()],
            )
            .unwrap();
        let info = runtime
            .start(
                CommandId::new(),
                project,
                seat,
                None,
                &configuration,
                TerminalSize {
                    rows: 24,
                    columns: 80,
                },
            )
            .unwrap();
        let write_runtime = runtime.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let writer = thread::spawn(move || {
            let outcome = write_runtime.write_input(
                project,
                seat,
                None,
                1,
                info.session,
                1,
                &vec![b'x'; MAX_INPUT_BYTES],
            );
            let _ = sender.send(outcome);
        });
        let outcome = match receiver.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(outcome)) => outcome,
            other => {
                let _ = runtime.stop(project, seat, info.session);
                let _ = writer.join();
                panic!("PTY write did not return promptly: {other:?}");
            }
        };
        writer.join().unwrap();
        assert!(matches!(
            outcome,
            TerminalInputOutcome::Written { .. } | TerminalInputOutcome::Uncertain { .. }
        ));
        let started = Instant::now();
        runtime.stop(project, seat, info.session).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        runtime.shutdown().unwrap();
    }

    #[test]
    fn process_group_guard_rejects_hull_and_system_groups() {
        assert_eq!(safe_process_group(Some(0)), None);
        assert_eq!(safe_process_group(Some(1)), None);
        assert_eq!(safe_process_group(Some(2)), Some(2));
        assert_eq!(safe_process_group(None), None);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn real_pty_echoes_input_resizes_and_deduplicates_sequence() {
        let root = tempfile::tempdir().unwrap();
        let runtime = TerminalRuntime::default();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let configuration = runtime
            .register_configuration(
                project,
                root.path(),
                Path::new("/bin/sh"),
                vec![
                    "-c".into(),
                    "printf ready; IFS= read -r line; printf 'result:%s:' \"$line\"; stty size; sleep 30"
                        .into(),
                ],
            )
            .unwrap();
        let info = runtime
            .start(
                CommandId::new(),
                project,
                seat,
                None,
                &configuration,
                TerminalSize {
                    rows: 24,
                    columns: 80,
                },
            )
            .unwrap();
        runtime
            .resize(
                project,
                seat,
                info.session,
                TerminalSize {
                    rows: 41,
                    columns: 103,
                },
            )
            .unwrap();
        assert_eq!(
            runtime
                .write_input(project, seat, None, 1, info.session, 1, b"hello\n")
                .unwrap(),
            TerminalInputOutcome::Written { accepted_bytes: 6 }
        );
        assert_eq!(
            runtime
                .write_input(project, seat, None, 1, info.session, 1, b"hello\n")
                .unwrap(),
            TerminalInputOutcome::Duplicate
        );
        assert!(
            runtime
                .write_input(project, seat, None, 1, info.session, 1, b"changed\n")
                .is_err()
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut collected = Vec::new();
        let mut after_sequence = 0;
        while Instant::now() < deadline {
            let page = runtime
                .output(
                    project,
                    seat,
                    TerminalCursor {
                        session: info.session,
                        after_sequence,
                    },
                    64 * 1024,
                )
                .unwrap();
            after_sequence = page.next.after_sequence;
            collected.extend(page.chunks.into_iter().flat_map(|chunk| chunk.bytes));
            let text = String::from_utf8_lossy(&collected);
            if text.contains("ready") && text.contains("result:hello:41 103") {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let text = String::from_utf8_lossy(&collected);
        assert!(text.contains("ready"), "startup output missing: {text:?}");
        assert!(
            text.contains("result:hello"),
            "input was not received: {text:?}"
        );
        assert!(text.contains("41 103"), "resize was not applied: {text:?}");
        let replacement = runtime
            .start(
                CommandId::new(),
                project,
                seat,
                Some(Generation::new(2).unwrap()),
                &configuration,
                TerminalSize {
                    rows: 24,
                    columns: 80,
                },
            )
            .unwrap();
        assert_ne!(replacement.session, info.session);
        assert!(
            runtime
                .write_input(project, seat, None, 1, replacement.session, 1, b"stale\n")
                .is_err()
        );
        runtime.shutdown().unwrap();
    }
}
