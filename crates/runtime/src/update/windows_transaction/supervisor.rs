//! Supervises the disposable Windows update fixture using the actual child process handle.

use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, PipeWriter, Read, Write},
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use hull_core::ContentHash;
use ring::rand::{SecureRandom, SystemRandom};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    System::{
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::WaitForSingleObject,
    },
};

use super::{
    Recovery, Transaction,
    health::{
        ACTIVATION_NONCE_ENV, MAX_RECEIPT_BYTES, NONCE_ENV, StartupPhase, activation_frame,
        executable_hash,
    },
    invalid, windows_launch,
};

const DEADLINE: Duration = Duration::from_secs(25);

/// Faults available only in the disposable supervisor fixture.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SupervisorScenario {
    Normal,
    Handoff,
    EarlyExit,
    Timeout,
    HoldAtLaunch,
    HoldBeforeConfirmation,
    HoldAfterConfirmation,
    FailActivation,
}

/// The process left running by the fixture supervisor.
#[derive(Debug)]
pub enum SupervisedRestart {
    Activated(u32),
    RestartedConfirmed(u32),
    Restored(u32),
}

impl Transaction {
    /// Switches to a previously staged and verified Windows fixture and supervises both startup phases.
    ///
    /// # Errors
    /// Returns an error if verified staging, recovery, or restart cannot be completed.
    pub fn supervise_restart(
        &self,
        expected: &ContentHash,
        scenario: SupervisorScenario,
        arguments: &[OsString],
    ) -> io::Result<SupervisedRestart> {
        self.validate_arguments(arguments)?;
        if &executable_hash(&self.root.join("staged/hull-app.exe"))? != expected {
            return Err(invalid(
                "staged Windows candidate does not match the expected digest",
            ));
        }
        self.begin_with_store()?;
        let result = self
            .retire_installed()
            .and_then(|()| self.activate_staged())
            .and_then(|()| self.launch_candidate(expected, scenario, arguments));
        match result {
            Ok(pid) => Ok(SupervisedRestart::Activated(pid)),
            Err(error) => {
                eprintln!("supervisor startup failed: {error}");
                match self.recover()? {
                    Recovery::Restored => {
                        let process = self
                            .command(arguments)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(self.log_file("supervisor-restored.log")?)
                            .spawn()?;
                        Ok(SupervisedRestart::Restored(process.id()))
                    }
                    Recovery::Confirmed => self.restart_confirmed(expected, arguments),
                    Recovery::NoUpdate => Err(error),
                }
            }
        }
    }

    /// Starts a candidate already durably authorized by a previous supervisor invocation.
    ///
    /// # Errors
    /// Returns an error if the update is not confirmed or the replacement fails to attach.
    pub fn restart_confirmed(
        &self,
        expected: &ContentHash,
        arguments: &[OsString],
    ) -> io::Result<SupervisedRestart> {
        self.validate_arguments(arguments)?;
        if self.recover()? != Recovery::Confirmed {
            return Err(invalid("expected a durably confirmed update"));
        }
        if &executable_hash(&self.root.join("installed/hull-app.exe"))? != expected {
            return Err(invalid(
                "confirmed Windows candidate does not match the expected digest",
            ));
        }
        let nonce = nonce()?;
        let mut command = self.command(arguments);
        command.env(NONCE_ENV, &nonce);
        let mut child = Candidate::start(
            &command,
            &self.log_file("supervisor-confirmed-restart.log")?,
        )?;
        let deadline = Instant::now() + DEADLINE;
        let result = child
            .verify_receipt(&nonce, expected, StartupPhase::RuntimeAttached, deadline)
            .and_then(|()| child.release());
        if result.is_err() {
            child.stop()?;
        }
        result.map(SupervisedRestart::RestartedConfirmed)
    }

    fn launch_candidate(
        &self,
        expected: &ContentHash,
        scenario: SupervisorScenario,
        arguments: &[OsString],
    ) -> io::Result<u32> {
        let nonce = nonce()?;
        let mut command = self.command(arguments);
        command.env(NONCE_ENV, &nonce).env(
            ACTIVATION_NONCE_ENV,
            if scenario == SupervisorScenario::Timeout {
                "invalid-fixture-challenge"
            } else {
                &nonce
            },
        );
        if scenario == SupervisorScenario::EarlyExit {
            command.arg("--invalid-update-fixture-argument");
        }
        let mut child = Candidate::start(&command, &self.log_file("supervisor-candidate.log")?)?;
        let deadline = Instant::now()
            + if scenario == SupervisorScenario::Timeout {
                Duration::from_secs(3)
            } else {
                DEADLINE
            };
        let result = if scenario == SupervisorScenario::HoldAtLaunch {
            announce("launched", child.pid).and_then(|()| hold_until(deadline))
        } else {
            self.activate_candidate(&mut child, &nonce, expected, scenario, deadline)
        };
        if result.is_err() {
            child.stop()?;
        }
        result
    }

    fn activate_candidate(
        &self,
        child: &mut Candidate,
        nonce: &str,
        expected: &ContentHash,
        scenario: SupervisorScenario,
        deadline: Instant,
    ) -> io::Result<u32> {
        child.verify_receipt(nonce, expected, StartupPhase::StoreReady, deadline)?;
        if scenario != SupervisorScenario::Handoff {
            announce("store-ready", child.pid)?;
        }
        if scenario == SupervisorScenario::HoldBeforeConfirmation {
            return hold_until(deadline);
        }
        if scenario == SupervisorScenario::FailActivation {
            child.stop()?;
            return Err(io::Error::other(
                "fixture interrupted activation before runtime attachment",
            ));
        }
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| invalid("missing candidate input pipe"))?;
        input.write_all(&activation_frame(nonce))?;
        drop(input);
        child.verify_receipt(nonce, expected, StartupPhase::RuntimeAttached, deadline)?;
        // Keep the rollback pending until the replacement has actually attached its runtime.
        // A StoreReady receipt alone only proves that the database opened successfully.
        self.confirm()?;
        if scenario != SupervisorScenario::Handoff {
            announce("confirmed", child.pid)?;
        }
        if scenario == SupervisorScenario::HoldAfterConfirmation {
            return hold_until(deadline);
        }
        child.release()
    }

    pub(super) fn validate_arguments(&self, arguments: &[OsString]) -> io::Result<()> {
        let expected_profile = self.profile.canonicalize()?;
        let actual_profile = match arguments {
            [] if self._profile_guard.is_some() => {
                let local = std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .filter(|dir| dir.is_absolute())
                    .ok_or_else(|| invalid("Windows local application data is unavailable"))?;
                local.join("Hull").canonicalize()?
            }
            [option, path] if option == "--data-dir" => {
                self.working_dir.join(path).canonicalize()?
            }
            _ => return Err(invalid("expected the bound data-directory arguments")),
        };
        if actual_profile != expected_profile {
            return Err(invalid(
                "restart profile does not match the bound update profile",
            ));
        }
        Ok(())
    }

    fn log_file(&self, log: &str) -> io::Result<File> {
        let output = OpenOptions::new()
            .append(true)
            .create(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.root.join(log))?;
        let metadata = output.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("expected a regular supervisor log"));
        }
        Ok(output)
    }

    fn command(&self, arguments: &[OsString]) -> Command {
        let mut command = Command::new(self.root.join("installed/hull-app.exe"));
        if self._profile_guard.is_some() && !arguments.is_empty() {
            command.arg("--data-dir").arg(&self.profile);
        } else {
            command.args(arguments);
        }
        command
            .current_dir(&self.working_dir)
            .env_remove(NONCE_ENV)
            .env_remove(ACTIVATION_NONCE_ENV);
        command
    }
}

fn announce(phase: &str, pid: u32) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "{phase} {pid}")?;
    output.flush()
}

fn hold_until(deadline: Instant) -> io::Result<u32> {
    thread::sleep(deadline.saturating_duration_since(Instant::now()));
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "fixture held the startup handoff",
    ))
}

fn nonce() -> io::Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("could not generate update challenge"))?;
    Ok(ContentHash::from_sha256_digest(bytes).to_string())
}

struct Candidate {
    process: OwnedHandle,
    pid: u32,
    stdin: Option<PipeWriter>,
    job: Option<OwnedHandle>,
    receipts: Receiver<io::Result<Vec<u8>>>,
}

impl Candidate {
    fn start(command: &Command, stderr: &File) -> io::Result<Self> {
        let job = create_job()?;
        let windows_launch::LaunchedProcess {
            handle,
            pid,
            stdin,
            stdout,
        } = windows_launch::spawn(command, &job, stderr)?;
        let (send, receipts) = mpsc::sync_channel(2);
        thread::Builder::new()
            .name("hull-update-receipts".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                for _ in 0..2 {
                    let mut line = Vec::new();
                    let result = reader
                        .by_ref()
                        .take(MAX_RECEIPT_BYTES as u64 + 1)
                        .read_until(b'\n', &mut line)
                        .and_then(|_| {
                            if line.len() <= MAX_RECEIPT_BYTES && line.last() == Some(&b'\n') {
                                Ok(line)
                            } else {
                                Err(io::Error::other(
                                    "candidate closed its receipt pipe or sent an invalid frame",
                                ))
                            }
                        });
                    let done = result.is_err();
                    if send.send(result).is_err() || done {
                        break;
                    }
                }
            })?;
        Ok(Self {
            process: handle,
            pid,
            stdin: Some(stdin),
            job: Some(job),
            receipts,
        })
    }

    fn verify_receipt(
        &mut self,
        nonce: &str,
        digest: &ContentHash,
        phase: StartupPhase,
        deadline: Instant,
    ) -> io::Result<()> {
        let receipt = self
            .receipts
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| io::Error::other(format!("candidate startup receipt: {error}")))??;
        Transaction::verify_child_receipt(&receipt, nonce, &self.process, self.pid, digest, phase)
    }

    fn stop(&mut self) -> io::Result<()> {
        drop(self.job.take());
        wait_for_stop(&self.process)
    }

    fn release(&mut self) -> io::Result<u32> {
        let job = self
            .job
            .as_ref()
            .ok_or_else(|| invalid("missing candidate job object"))?;
        set_job_limit(job, 0)?;
        drop(self.job.take());
        Ok(self.pid)
    }
}

fn wait_for_stop(child: &OwnedHandle) -> io::Result<()> {
    // SAFETY: The child owns a live process handle through this bounded wait.
    if unsafe { WaitForSingleObject(child.as_raw_handle(), 5_000) } != WAIT_OBJECT_0 {
        return Err(io::Error::other(
            "candidate did not stop before update recovery",
        ));
    }
    Ok(())
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: No name or custom security attributes are needed by this private job.
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a newly owned handle.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    set_job_limit(&job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
    Ok(job)
}

fn set_job_limit(job: &OwnedHandle, flags: u32) -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = flags;
    // SAFETY: The live job handle and initialized buffer match the information class.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
