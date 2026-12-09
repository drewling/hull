//! The directory switch used to qualify Windows installation and rollback behavior.

use std::{
    fs::{self, File, OpenOptions},
    io,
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

use crate::project_root::windows::open_project_path;

mod database;
mod handoff;
pub mod health;
mod staging;
mod supervisor;
mod windows_launch;
pub use handoff::{FixtureHandoff, WINDOWS_UPDATE_FIXTURE_ENV};
pub use supervisor::{SupervisedRestart, SupervisorScenario};

const INSTALLED: &str = "installed";
const STAGED: &str = "staged";
const PREVIOUS: &str = "previous";
const PENDING: &str = "update.pending";
const CONFIRMED: &str = "update.confirmed";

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
    _ancestors: Vec<cap_std::fs::Dir>,
    _lock: File,
}

impl Transaction {
    /// Opens an existing transaction directory and obtains its exclusive lock.
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = std::path::absolute(root)?;
        let ancestors = open_project_path(&root)?;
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
            root,
            _ancestors: ancestors,
            _lock: lock,
        })
    }

    /// Records a pending switch before moving either installation directory.
    pub fn begin(&self) -> io::Result<()> {
        self.expect_layout([true, true, false])?;
        if self.marker(CONFIRMED)? {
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
        self.rename(PENDING, CONFIRMED)
    }

    /// Recovers the old installation after an incomplete switch.
    ///
    /// The previous installation is retained after confirmation until the caller explicitly
    /// retires that backup.
    pub fn recover(&self) -> io::Result<Recovery> {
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

        match self.layout()? {
            [true, true, false] => {}
            [false, true, true] => self.rename(PREVIOUS, INSTALLED)?,
            [true, false, true] => {
                // Restore while the candidate still occupies the live slot. If moving it succeeds,
                // a later recovery can finish the directory switch without restoring data again.
                let _store = self.restore_pending_store()?;
                self.rename(INSTALLED, STAGED)?;
                self.rename(PREVIOUS, INSTALLED)?;
            }
            _ => return Err(invalid("unexpected update layout")),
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

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
