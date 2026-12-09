//! Installed-app handoff for the isolated Windows update fixture.

use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use hull_core::ContentHash;
use serde::Deserialize;
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
};

use super::{SupervisedRestart, SupervisorScenario, Transaction, health::executable_hash, invalid};

pub const WINDOWS_UPDATE_FIXTURE_ENV: &str = "HULL_WINDOWS_UPDATE_FIXTURE";
const FIXTURE_TAG: &str = "v0.1.0-alpha.11";
const HELPER: &str = "windows_update_fixture.exe";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    helper_sha256: ContentHash,
    candidate_sha256: ContentHash,
}

/// Connects the fixture About action to the pinned local helper and candidate.
pub struct FixtureHandoff {
    root: PathBuf,
    descriptor: Descriptor,
}

impl FixtureHandoff {
    /// Reads the configuration only from a marked fixture containing the running desktop.
    pub fn from_running_install(data: &Path) -> io::Result<Self> {
        let executable = std::env::current_exe()?.canonicalize()?;
        let installed = executable
            .parent()
            .ok_or_else(|| invalid("expected a fixture executable"))?;
        let root = installed
            .parent()
            .ok_or_else(|| invalid("expected a fixture root"))?;
        if executable != root.join("installed/hull-app.exe")
            || fs::read(root.join(".hull-update-fixture"))? != b"Hull isolated update fixture"
            || data.canonicalize()? != root.join("data").canonicalize()?
        {
            return Err(invalid("expected an isolated Windows update installation"));
        }
        let config = fs::File::open(root.join("fixture-update.json"))?;
        let mut bytes = Vec::new();
        config.take(513).read_to_end(&mut bytes)?;
        if bytes.len() > 512 {
            return Err(invalid("invalid Windows update fixture configuration"));
        }
        let descriptor: Descriptor = serde_json::from_slice(&bytes)?;
        if executable_hash(&root.join(HELPER))? != descriptor.helper_sha256 {
            return Err(invalid("Windows update helper digest does not match"));
        }
        Ok(Self {
            root: root.to_owned(),
            descriptor,
        })
    }

    /// Authenticates the local staged release and waits for the helper's original-process handle.
    pub fn prepare(&self) -> io::Result<ArmedHandoff> {
        // Use the app's original argument list for the restarted process.
        let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
        let mut stage = self.command();
        let status = stage
            .args([
                "stage-handoff",
                FIXTURE_TAG,
                self.descriptor.candidate_sha256.as_str(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(invalid("The staged Windows release could not be verified."));
        }
        let mut process = self
            .command()
            .arg("handoff")
            .arg(self.descriptor.candidate_sha256.as_str())
            .arg(std::process::id().to_string())
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = process
            .stdout
            .take()
            .ok_or_else(|| invalid("missing updater handoff pipe"))?;
        let (ready, receipt) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("hull-update-handoff".into())
            .spawn(move || {
                let mut byte = [0];
                let _ = ready.send(output.read_exact(&mut byte).map(|()| byte[0]));
            })?;
        let mut handoff = ArmedHandoff {
            process,
            committed: false,
        };
        match receipt.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(b'R')) => Ok(handoff),
            _ => {
                handoff.cancel();
                Err(invalid(
                    "The Windows updater did not acknowledge the running app.",
                ))
            }
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(self.root.join(HELPER));
        command
            .arg(&self.root)
            .env_remove(WINDOWS_UPDATE_FIXTURE_ENV);
        command
    }
}

/// Holds a prepared helper until Hull finishes draining the old runtime.
pub struct ArmedHandoff {
    process: Child,
    committed: bool,
}

impl ArmedHandoff {
    /// Authorizes switching after the original app exits successfully.
    pub fn arm_after_drain(mut self) -> io::Result<()> {
        let mut input = self
            .process
            .stdin
            .take()
            .ok_or_else(|| invalid("missing updater authorization pipe"))?;
        input.write_all(b"A")?;
        self.committed = true;
        Ok(())
    }

    fn cancel(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.kill();
    }
}

impl Drop for ArmedHandoff {
    fn drop(&mut self) {
        if !self.committed {
            self.cancel();
        }
    }
}

impl Transaction {
    /// Waits for a verified original executable and a completed drain before altering the slots.
    pub fn accept_fixture_handoff(
        &self,
        original_pid: u32,
        expected: &ContentHash,
        arguments: &[OsString],
    ) -> io::Result<SupervisedRestart> {
        let original =
            open_verified_original(original_pid, &self.root.join("installed/hull-app.exe"))?;
        io::stdout().write_all(b"R")?;
        io::stdout().flush()?;
        let mut authorization = [0];
        io::stdin().read_exact(&mut authorization)?;
        if authorization != [b'A'] {
            return Err(invalid("updater did not receive a completed drain"));
        }
        // SAFETY: We own the original process handle during the bounded wait and status query.
        if unsafe { WaitForSingleObject(original.as_raw_handle(), 25_000) } != WAIT_OBJECT_0 {
            return Err(invalid("old Hull did not exit before the update deadline"));
        }
        let mut exit_code = 0;
        // SAFETY: The original process handle remains live and exit_code is writable.
        if unsafe { GetExitCodeProcess(original.as_raw_handle(), &mut exit_code) } == 0
            || exit_code != 0
        {
            return Err(invalid(
                "old Hull did not exit successfully after its drain",
            ));
        }
        eprintln!("hull: verified old Hull exit after drain");
        self.supervise_restart(expected, SupervisorScenario::Handoff, arguments)
    }

    /// Stages the signed fixture release before the running application begins draining.
    pub fn stage_fixture_handoff(&self, tag: &str, expected: &ContentHash) -> io::Result<()> {
        let key: [u8; 32] = fs::read(self.root.join("fixture-publisher.pub"))?
            .try_into()
            .map_err(|_| invalid("invalid fixture publisher pin"))?;
        self.stage_signed_release(tag, &key)
            .map_err(io::Error::other)?;
        if &executable_hash(&self.root.join("staged/hull-app.exe"))? != expected {
            return Err(invalid(
                "staged Windows candidate does not match the expected digest",
            ));
        }
        Ok(())
    }
}

fn open_verified_original(pid: u32, expected: &Path) -> io::Result<OwnedHandle> {
    // SAFETY: The requested handle only permits verifying and waiting on the old app.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcess returned a new handle.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut path = vec![0; 32768];
    let mut limit = path.len() as u32;
    // SAFETY: The process remains open and path has at least limit writable UTF-16 units.
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut limit)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let executable = PathBuf::from(OsString::from_wide(&path[..limit as usize]));
    if executable.canonicalize()? != expected.canonicalize()? {
        return Err(invalid(
            "updater parent image does not match the old Hull installation",
        ));
    }
    Ok(process)
}
