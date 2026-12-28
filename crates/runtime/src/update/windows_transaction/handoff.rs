//! Installed-app handoff for the Windows update helper and isolated fixture.

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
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
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
};

use super::{SupervisedRestart, SupervisorScenario, Transaction, health::executable_hash, invalid};

pub const WINDOWS_UPDATE_FIXTURE_ENV: &str = "HULL_WINDOWS_UPDATE_FIXTURE";
const FIXTURE_TAG: &str = "v0.1.0-alpha.11";
const HELPER: &str = "windows_update_fixture.exe";
const MANAGED_HELPER: &str = "hull-updater.exe";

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
        let process = self
            .command()
            .arg("handoff")
            .arg(self.descriptor.candidate_sha256.as_str())
            .arg(std::process::id().to_string())
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        ArmedHandoff::await_ready(process)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(self.root.join(HELPER));
        command
            .arg(&self.root)
            .env_remove(WINDOWS_UPDATE_FIXTURE_ENV);
        command
    }
}

/// A verified production helper bound to this managed executable and data profile.
pub struct ManagedHandoff {
    root: PathBuf,
    profile: PathBuf,
    working_dir: PathBuf,
    arguments: Vec<OsString>,
}

/// Reports whether this build can safely offer an in-place Windows update.
pub fn managed_install_available() -> bool {
    option_env!("HULL_WINDOWS_UPDATE_PUBLIC_KEY").is_some() && managed_install_root().is_ok()
}

fn default_managed_profile() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| invalid("Windows local application data is unavailable"))?
        .canonicalize()?;
    let default = local.join("Hull");
    match default.canonicalize() {
        Ok(profile) => Ok(profile),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(default),
        Err(error) => Err(error),
    }
}

/// Returns the stable launcher when the desktop is running from a verified managed install.
pub fn managed_launcher_for_running_install() -> io::Result<PathBuf> {
    Ok(managed_install_root()?.join(MANAGED_HELPER))
}

/// Starts the managed desktop from the stable helper after completing any interrupted update.
/// Desktop arguments, including Quick Entry and an explicit data directory, are forwarded.
pub fn launch_managed(arguments: &[OsString]) -> io::Result<()> {
    if arguments
        .iter()
        .any(|argument| argument == "--install-managed")
    {
        return Err(invalid("the managed launcher cannot install itself"));
    }
    let executable = std::env::current_exe()?.canonicalize()?;
    let root = executable
        .parent()
        .ok_or_else(|| invalid("managed launcher has no installation root"))?;
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| invalid("Windows local application data is unavailable"))?;
    if root != local.join("Hull Desktop").canonicalize()? || executable != root.join(MANAGED_HELPER)
    {
        return Err(invalid(
            "launcher is not running from the managed installation",
        ));
    }
    hull_store::prepare_data_root(root)?.verify_private()?;
    if executable_hash(&executable)? != helper_digest(root)? {
        return Err(invalid("managed updater digest changed"));
    }
    let (_, recovered_profile) = Transaction::recover_for_managed_launch(root)?;
    let mut command = Command::new(root.join("installed/hull-app.exe"));
    if let Some(profile) = recovered_profile {
        let mut explicit_profile = false;
        for (index, argument) in arguments.iter().enumerate() {
            if argument == "--data-dir" {
                let path = arguments
                    .get(index + 1)
                    .ok_or_else(|| invalid("missing launch data directory"))?;
                if PathBuf::from(path).canonicalize()? != profile {
                    return Err(invalid(
                        "launch profile does not match the recovered update",
                    ));
                }
                explicit_profile = true;
            }
        }
        if !explicit_profile && profile != default_managed_profile()? {
            command.arg("--data-dir").arg(profile);
        }
    }
    command.args(arguments).spawn()?;
    Ok(())
}

impl ManagedHandoff {
    /// Binds the current managed desktop, profile, working directory and restart arguments.
    pub fn from_running_install(data: &Path) -> io::Result<Self> {
        let root = managed_install_root()?;
        let working_dir = std::env::current_dir()?.canonicalize()?;
        let profile = data.canonicalize()?;
        // Restart only the bound profile. Quick Entry and Send To arguments are one-shot requests.
        let arguments = if profile == default_managed_profile()? {
            Vec::new()
        } else {
            vec![OsString::from("--data-dir"), profile.as_os_str().to_owned()]
        };
        let transaction = Transaction::open_for_profile(&root, &profile, &working_dir)?;
        transaction.validate_arguments(&arguments)?;
        drop(transaction);
        Ok(Self {
            root,
            profile,
            working_dir,
            arguments,
        })
    }

    /// Opens the external helper and waits for it to authenticate the old process.
    pub fn prepare(&self, expected: &ContentHash) -> io::Result<ArmedHandoff> {
        if executable_hash(&self.root.join("staged/hull-app.exe"))? != *expected {
            return Err(invalid("staged Windows candidate digest changed"));
        }
        let process = Command::new(self.root.join(MANAGED_HELPER))
            .arg("--handoff")
            .arg(&self.root)
            .arg(&self.profile)
            .arg(&self.working_dir)
            .arg(expected.as_str())
            .arg(std::process::id().to_string())
            .args(&self.arguments)
            .current_dir(&self.working_dir)
            .env_remove(WINDOWS_UPDATE_FIXTURE_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        ArmedHandoff::await_ready(process)
    }

    /// The private directory containing installed and staged slots.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The profile pinned when this handoff was created.
    pub fn profile(&self) -> &Path {
        &self.profile
    }

    /// The working directory pinned when this handoff was created.
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }
}

fn managed_install_root() -> io::Result<PathBuf> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let root = executable
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| invalid("Hull is not running from a managed installation"))?;
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| invalid("Windows local application data is unavailable"))?;
    if root.canonicalize()? != local.join("Hull Desktop").canonicalize()?
        || executable != root.join("installed/hull-app.exe")
    {
        return Err(invalid("Hull is not running from its managed installation"));
    }
    hull_store::prepare_data_root(root)?.verify_private()?;
    if executable_hash(&root.join(MANAGED_HELPER))? != helper_digest(root)? {
        return Err(invalid("managed updater digest changed"));
    }
    Ok(root.to_owned())
}

fn helper_digest(root: &Path) -> io::Result<ContentHash> {
    let path = root.join("hull-updater.sha256");
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid("invalid managed updater digest record"));
    }
    let mut bytes = Vec::new();
    file.take(66).read_to_end(&mut bytes)?;
    if bytes.len() != 65 || bytes[64] != b'\n' {
        return Err(invalid("invalid managed updater digest record"));
    }
    let hex = std::str::from_utf8(&bytes[..64])
        .map_err(|_| invalid("invalid managed updater digest record"))?;
    ContentHash::new(hex).map_err(|_| invalid("invalid managed updater digest record"))
}

/// Holds a prepared helper until Hull finishes draining the old runtime.
pub struct ArmedHandoff {
    process: Child,
    committed: bool,
}

impl ArmedHandoff {
    fn await_ready(process: Child) -> io::Result<Self> {
        let mut process = process;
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
        let mut handoff = Self {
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
    pub fn accept_verified_handoff(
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
