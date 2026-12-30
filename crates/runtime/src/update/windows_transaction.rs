//! The directory switch for Windows installation and rollback behavior.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, MOVEFILE_WRITE_THROUGH,
        MoveFileExW,
    },
};

use super::StagedWindowsUpdate;
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};

mod database;
mod handoff;
pub mod health;
mod retention;
mod staging;
mod supervisor;
mod windows_launch;
pub use handoff::{
    ManagedHandoff, launch_managed, managed_install_available, managed_launcher_for_running_install,
};
pub use hull_store::prepare_data_root as prepare_private_data_root;
pub use supervisor::SupervisedRestart;

const INSTALLED: &str = "installed";
const STAGED: &str = "staged";
const PREVIOUS: &str = "previous";
const PENDING: &str = "update.pending";
const CONFIRMED: &str = "update.confirmed";
const RETIRING: &str = "update.retiring";

/// Reports what the on-disk transaction accepted or restored.
#[derive(Debug, Eq, PartialEq)]
pub enum Recovery {
    NoUpdate,
    Restored,
    Confirmed,
}

/// An exclusive transaction over the three installation slots in a pinned directory.
pub struct Transaction {
    root: PathBuf,
    profile: PathBuf,
    working_dir: PathBuf,
    _profile_guard: Option<hull_store::DataRootGuard>,
    _ancestors: Vec<cap_std::fs::Dir>,
    _lock: File,
}

impl Transaction {
    /// Publishes a complete extracted release as the first managed installation.
    pub(super) fn bootstrap_from_layout(&self, source: &Path) -> io::Result<()> {
        if self.has_slot(INSTALLED)?
            || self.has_slot(STAGED)?
            || self.has_slot(PREVIOUS)?
            || self.marker(PENDING)?
            || self.marker(CONFIRMED)?
            || self.has_slot(RETIRING)?
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a managed Hull installation already exists",
            ));
        }
        let root = hull_store::prepare_data_root(&self.root)?;
        root.verify_private()?;
        let name = format!("install-preparing-{}", uuid::Uuid::now_v7().simple());
        let temporary = self.root.join(&name);
        let directory =
            hull_store::create_private_staging_directory(&root.try_clone_directory()?, &name)?;
        drop(directory);
        let mut cleanup = BootstrapCleanup {
            directory: temporary.clone(),
            helper: None,
            helper_digest: None,
        };
        let staging = hull_store::prepare_data_root(&temporary)?;
        staging.verify_private()?;
        super::windows_managed_install::copy_verified_layout(source, &temporary)?;
        drop(staging);
        let helper_path = self.root.join("hull-updater.exe");
        let mut helper = hull_store::create_private_staging_file(
            &root.try_clone_directory()?,
            "hull-updater.exe",
        )
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("create updater outside slot: {error}"),
            )
        })?;
        cleanup.helper = Some(helper_path);
        let mut source_helper =
            File::open(temporary.join("hull-updater.exe")).map_err(|error| {
                io::Error::new(error.kind(), format!("open staged updater: {error}"))
            })?;
        let expected_bytes = source_helper.metadata()?.len();
        if io::copy(&mut source_helper, &mut helper).map_err(|error| {
            io::Error::new(error.kind(), format!("copy external updater: {error}"))
        })? != expected_bytes
        {
            return Err(invalid("external updater copy was incomplete"));
        }
        helper.sync_all().map_err(|error| {
            io::Error::new(error.kind(), format!("sync external updater: {error}"))
        })?;
        drop(helper);
        drop(source_helper);
        let helper_digest = health::executable_hash(&temporary.join("hull-updater.exe"))?;
        let digest_path = self.root.join("hull-updater.sha256");
        let mut digest_file = hull_store::create_private_staging_file(
            &root.try_clone_directory()?,
            "hull-updater.sha256",
        )?;
        cleanup.helper_digest = Some(digest_path);
        writeln!(digest_file, "{helper_digest}")?;
        digest_file.sync_all()?;
        drop(digest_file);
        self.rename(&name, INSTALLED).map_err(|error| {
            io::Error::new(error.kind(), format!("publish installed slot: {error}"))
        })?;
        cleanup.helper = None;
        cleanup.helper_digest = None;
        drop(cleanup);
        Ok(())
    }

    /// Publishes a verified download into the stable staging slot under this installation lock.
    /// Retain the last rollback pair until the next replacement confirms startup.
    pub fn publish_verified_staging(&self, staged: StagedWindowsUpdate) -> io::Result<()> {
        let payload = staged.payload();
        let parent = payload
            .parent()
            .ok_or_else(|| invalid("verified staging has no installation root"))?;
        if parent.canonicalize()? != self.root.canonicalize()? {
            return Err(invalid("verified staging belongs to another installation"));
        }
        self.quarantine_abandoned_stage()?;
        self.archive_confirmed()?;
        self.expect_layout([true, false, false])?;
        let name = payload
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("invalid verified staging name"))?;
        self.rename(name, STAGED)
    }

    fn quarantine_abandoned_stage(&self) -> io::Result<Option<PathBuf>> {
        if self.marker(PENDING)? {
            return Err(invalid("an update is pending"));
        }
        if !self.has_slot(STAGED)? {
            return Ok(None);
        }
        // A previous About attempt may have stopped after publishing but before arming
        // the helper. Keep those bytes for diagnosis while freeing the stable slot.
        let abandoned = format!("update-abandoned-{}", uuid::Uuid::now_v7().simple());
        self.rename(STAGED, &abandoned)?;
        Ok(Some(self.root.join(abandoned)))
    }

    /// Opens an existing transaction directory and obtains its exclusive lock.
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = std::path::absolute(root)?;
        let ancestors = pin_update_path(&root)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root.join("update.lock"))?;
        let metadata = lock.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("invalid update lock"));
        }
        Ok(Self {
            profile: root.join("data"),
            working_dir: root.join("project"),
            root,
            _profile_guard: None,
            _ancestors: ancestors,
            _lock: lock,
        })
    }

    /// Binds a transaction to the running desktop's profile and working directory.
    /// Relative profile paths are resolved from the original working directory.
    ///
    /// # Errors
    /// Returns an error if either path cannot be pinned, the profile cannot be used safely,
    /// or a path lies inside a directory that may be moved by the update.
    pub fn open_for_profile(root: &Path, profile: &Path, working_dir: &Path) -> io::Result<Self> {
        let transaction = Self::open(root)?.bind_profile(profile, working_dir)?;
        // Preflight the live database for a new update. Recovery instead verifies the
        // bound snapshot at the point it is needed; never walk unrelated worktrees.
        if let Some(guard) = &transaction._profile_guard {
            guard.verify_database("hull.sqlite")?;
        }
        Ok(transaction)
    }

    fn bind_profile(mut self, profile: &Path, working_dir: &Path) -> io::Result<Self> {
        let managed_root = self.root.canonicalize()?;
        hull_store::prepare_data_root(&managed_root)?.verify_private()?;

        let working_dir = std::path::absolute(working_dir)?;
        let working_pins = pin_update_path(&working_dir)?;
        let working_dir = working_dir.canonicalize()?;
        let profile = std::path::absolute(working_dir.join(profile))?;
        let profile_pins = pin_update_path(&profile)?;
        let profile = profile.canonicalize()?;
        let profile_guard = hull_store::prepare_data_root(&profile)?;
        profile_guard.verify_private()?;
        let database = fs::symlink_metadata(profile.join("hull.sqlite"))?;
        if !database.is_file() || database.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid(
                "the update profile needs an existing Hull database",
            ));
        }
        if profile == managed_root
            || [INSTALLED, STAGED, PREVIOUS, RETIRING].iter().any(|slot| {
                let slot = managed_root.join(slot);
                profile.starts_with(&slot) || working_dir.starts_with(&slot)
            })
        {
            return Err(invalid("update paths overlap the installation slots"));
        }
        self.profile = profile;
        self.working_dir = working_dir;
        self._profile_guard = Some(profile_guard);
        self._ancestors.extend(working_pins);
        self._ancestors.extend(profile_pins);
        Ok(self)
    }

    /// Recovers a managed update using only its durable, verified profile binding.
    /// The stable launcher calls this before starting the movable desktop executable.
    pub fn recover_for_managed_launch(root: &Path) -> io::Result<(Recovery, Option<PathBuf>)> {
        let transaction = Self::open(root)?;
        if !transaction.marker(PENDING)? {
            return transaction.recover().map(|recovery| (recovery, None));
        }
        let profile = transaction
            .pending_profile()?
            .ok_or_else(|| invalid("pending managed update has no profile binding"))?;
        // Recovery launches no child. The original working directory may be gone;
        // the absolute profile is the only directory the rollback needs to bind.
        let recovery = transaction.bind_profile(&profile, &profile)?.recover()?;
        Ok((recovery, Some(profile)))
    }

    /// Records a pending switch before moving either installation directory.
    pub fn begin(&self) -> io::Result<()> {
        self.expect_layout([true, true, false])?;
        if self.marker(CONFIRMED)? || self.has_slot(RETIRING)? {
            return Err(invalid(
                "a confirmed transaction still retains its previous installation",
            ));
        }
        let pending = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.root.join(PENDING))?;
        pending.sync_all()
    }

    /// Moves the old installation aside while keeping it available for recovery.
    pub fn retire_installed(&self) -> io::Result<()> {
        self.expect_pending([true, true, false])?;
        self.rename(INSTALLED, PREVIOUS)
    }

    /// Places the staged installation at the stable path.
    pub fn activate_staged(&self) -> io::Result<()> {
        self.expect_pending([false, true, true])?;
        self.rename(STAGED, INSTALLED)
    }

    /// Records that the restarted application reported healthy.
    fn confirm(&self) -> io::Result<()> {
        self.expect_pending([true, false, true])?;
        self.rename(PENDING, CONFIRMED)?;
        // The live previous/confirmed pair now supersedes older archives. Cleanup failure
        // must never turn a healthy startup into a rollback.
        if let Err(error) = self.prune_archives() {
            tracing::warn!(%error, "could not prune obsolete Windows updates");
        }
        Ok(())
    }

    /// Recovers the old installation after an incomplete switch.
    ///
    /// The previous installation is retained after confirmation until the caller explicitly
    /// retires that backup.
    pub fn recover(&self) -> io::Result<Recovery> {
        if self.has_slot(RETIRING)? {
            self.archive_confirmed()?;
        }
        if self.marker(CONFIRMED)? {
            self.expect_layout([true, false, true])?;
            if self.marker(PENDING)? {
                return Err(invalid("update markers conflict"));
            }
            return Ok(Recovery::Confirmed);
        }
        if !self.marker(PENDING)? {
            if self.has_slot(PREVIOUS)? {
                return Err(invalid("previous installation has no transaction record"));
            }
            return Ok(Recovery::NoUpdate);
        }

        let pending = self.pending_store()?;
        match self.layout()? {
            [true, true, false] => {}
            [false, true, true] => self.rename(PREVIOUS, INSTALLED)?,
            [true, false, true] => {
                // Restore while the candidate still occupies the live slot. If moving it succeeds,
                // a later recovery can finish the directory switch without restoring data again.
                if let Some((store, record)) = &pending {
                    store.restore(&record.snapshot_name(), &record.digest)?;
                }
                self.rename(INSTALLED, STAGED)?;
                self.rename(PREVIOUS, INSTALLED)?;
            }
            _ => return Err(invalid("unexpected update layout")),
        }
        // Only the original installation is live now. A crash before marker removal
        // resumes in the pre-switch layout and never needs to restore the snapshot again.
        if let Some((store, record)) = &pending {
            store.discard_snapshot(&record.snapshot_name(), &record.digest)?;
        }
        fs::remove_file(self.root.join(PENDING))?;
        Ok(Recovery::Restored)
    }

    fn expect_pending(&self, expected: [bool; 3]) -> io::Result<()> {
        if !self.marker(PENDING)? || self.marker(CONFIRMED)? {
            return Err(invalid("expected a pending update"));
        }
        self.expect_layout(expected)
    }

    fn expect_layout(&self, expected: [bool; 3]) -> io::Result<()> {
        if self.layout()? == expected {
            Ok(())
        } else {
            Err(invalid("unexpected update layout"))
        }
    }

    fn layout(&self) -> io::Result<[bool; 3]> {
        Ok([
            self.has_slot(INSTALLED)?,
            self.has_slot(STAGED)?,
            self.has_slot(PREVIOUS)?,
        ])
    }

    fn has_slot(&self, slot: &str) -> io::Result<bool> {
        self.entry_exists(slot, true)
    }

    fn marker(&self, marker: &str) -> io::Result<bool> {
        self.entry_exists(marker, false)
    }

    fn entry_exists(&self, name: &str, is_directory: bool) -> io::Result<bool> {
        match fs::symlink_metadata(self.root.join(name)) {
            Ok(metadata)
                if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                    && metadata.is_dir() == is_directory =>
            {
                Ok(true)
            }
            Ok(_) => Err(invalid("unexpected update entry type")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let wide = |name| {
            self.root
                .join(name)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<u16>>()
        };
        let (from, to) = (wide(from), wide(to));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            // SAFETY: Both arguments are terminated UTF-16 paths in the pinned update directory.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            let can_retry = matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            );
            if !can_retry || Instant::now() >= deadline {
                return Err(error);
            }
            // Recently closed executables can still have short-lived Windows sharing locks.
            thread::sleep(Duration::from_millis(100));
        }
    }
}

pub(super) fn pin_update_path(path: &Path) -> io::Result<Vec<Dir>> {
    use std::path::Component;

    let mut components = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) =
        (components.next(), components.next())
    else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut volume = PathBuf::from(prefix.as_os_str());
    volume.push(Path::new("\\"));
    let root = Dir::open_ambient_dir(volume, ambient_authority())?;
    let mut ancestors = vec![root];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let parent = ancestors.last().ok_or(io::ErrorKind::InvalidInput)?;
        let child = parent.open_dir_nofollow(Path::new(name))?;
        let child = child.into_std_file();
        if child.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("update path contains a reparse point"));
        }
        ancestors.push(Dir::from_std_file(child));
    }
    Ok(ancestors)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Removes only the two direct children that this bootstrap created if publication fails.
struct BootstrapCleanup {
    directory: PathBuf,
    helper: Option<PathBuf>,
    helper_digest: Option<PathBuf>,
}

impl Drop for BootstrapCleanup {
    fn drop(&mut self) {
        if self.directory.exists() {
            drop(fs::remove_dir_all(&self.directory));
        }
        if let Some(helper) = &self.helper {
            drop(fs::remove_file(helper));
        }
        if let Some(digest) = &self.helper_digest {
            drop(fs::remove_file(digest));
        }
    }
}

#[cfg(test)]
mod profile_tests;
