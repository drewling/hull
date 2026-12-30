//! Backup and restore without running the Hull schema migrator.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};

use hull_core::ContentHash;
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx,
};

use super::{BUSY_TIMEOUT, COORDINATOR_LOCK_WAIT, HULL_APPLICATION_ID, acquire_coordinator_lock};
use crate::{DataRootGuard, create_private_staging_file, prepare_data_root};

const DATABASE: &str = "hull.sqlite";

/// Pins the data root and holds the same coordinator lock used by the application.
pub struct UpdateStore {
    root: PathBuf,
    directory: File,
    _root_guard: DataRootGuard,
    _lock: File,
}

impl UpdateStore {
    /// Opens the existing Store for a maintenance operation without running migrations.
    ///
    /// # Errors
    /// Returns an error if another process owns the coordinator or the Store is unavailable.
    pub fn lock(root: &Path) -> io::Result<Self> {
        let root = std::path::absolute(root)?;
        let root_guard = prepare_data_root(&root)?;
        let directory = root_guard.try_clone_directory()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root.join("hull.sqlite.lock"))?;
        ensure_plain(&lock.metadata()?)?;
        acquire_coordinator_lock(&lock, COORDINATOR_LOCK_WAIT).map_err(io::Error::other)?;
        validate_database_files(&root, DATABASE)?;
        Ok(Self {
            root,
            directory,
            _root_guard: root_guard,
            _lock: lock,
        })
    }

    /// Reads the physical Windows identity of the pinned data root.
    ///
    /// # Errors
    /// Returns an error when the filesystem does not provide a persistent directory identity.
    pub fn root_identity(&self) -> io::Result<(u64, [u8; 16])> {
        let mut id = FILE_ID_INFO::default();
        // SAFETY: The pinned directory handle is live and id is writable.
        if unsafe {
            GetFileInformationByHandleEx(
                self.directory.as_raw_handle().cast(),
                FileIdInfo,
                (&mut id as *mut FILE_ID_INFO).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((id.VolumeSerialNumber, id.FileId.Identifier))
    }

    /// Creates an owner-only standalone SQLite snapshot, including committed WAL pages.
    ///
    /// # Errors
    /// Returns an error if the source is unavailable, a snapshot already exists, or SQLite fails.
    pub fn snapshot(&self, name: &str) -> io::Result<ContentHash> {
        self._root_guard.verify_database(DATABASE)?;
        let file = create_private_staging_file(&self.directory, name)?;
        drop(file);
        let source = read_database(&self.root.join(DATABASE))?;
        let path = self.root.join(name);
        let mut snapshot = write_database(&path)?;
        copy_database(&source, &mut snapshot)?;
        snapshot
            .pragma_update(None, "journal_mode", "DELETE")
            .map_err(io::Error::other)?;
        validate_contents(&snapshot)?;
        drop(snapshot);
        let mut file = plain_file(&path, true)?;
        file.sync_all()?;
        hash_file(&mut file)
    }

    /// Removes a private snapshot from this locked profile only if its bytes still match.
    /// A retry after successful deletion has nothing to do.
    ///
    /// # Errors
    /// Returns an error if the name, permissions or digest cannot be verified or deletion fails.
    pub fn discard_snapshot(&self, name: &str, expected: &ContentHash) -> io::Result<()> {
        let id = name
            .strip_prefix("update-")
            .and_then(|name| name.strip_suffix(".sqlite"));
        if !id.is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            return Err(invalid("invalid update snapshot name"));
        }
        match self._root_guard.verify_database(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        }
        let leaf = std::ffi::CString::new(name)?;
        crate::replace_in_directory(&self.directory, &leaf, Some(expected), None::<io::Empty>)
            .map(drop)
            .map_err(|_| invalid("could not delete verified update snapshot"))
    }

    /// Restores a verified snapshot into the existing SQLite database using a SQLite transaction.
    ///
    /// # Errors
    /// Returns an error if the root, snapshot or live database cannot be safely accessed or restored.
    pub fn restore(&self, name: &str, expected: &ContentHash) -> io::Result<()> {
        if Path::new(name).file_name().and_then(|part| part.to_str()) != Some(name) {
            return Err(invalid("invalid update snapshot name"));
        }
        let path = self.root.join(name);
        self._root_guard.verify_database(name)?;
        let mut pinned = plain_file(&path, false)?;
        if &hash_file(&mut pinned)? != expected {
            return Err(invalid("update database snapshot digest changed"));
        }
        for suffix in ["-wal", "-shm", "-journal"] {
            match fs::symlink_metadata(self.root.join(format!("{name}{suffix}"))) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
                Ok(_) => return Err(invalid("update snapshot is not a standalone database")),
            }
        }
        let source = read_database(&path)?;
        validate_contents(&source)?;
        // The candidate may have changed the destination since the snapshot.
        self._root_guard.verify_database(DATABASE)?;
        let mut target = write_database(&self.root.join(DATABASE))?;
        copy_database(&source, &mut target)?;
        validate_contents(&target)
    }
}

fn validate_database_files(root: &Path, name: &str) -> io::Result<()> {
    ensure_plain(&fs::symlink_metadata(root.join(name))?)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        match fs::symlink_metadata(root.join(format!("{name}{suffix}"))) {
            Ok(metadata) => ensure_plain(&metadata)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn ensure_plain(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(());
    }
    Err(invalid("expected a plain update database file"))
}

fn plain_file(path: &Path, write: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .share_mode(if write {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    ensure_plain(&file.metadata()?)?;
    Ok(file)
}

fn hash_file(file: &mut File) -> io::Result<ContentHash> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(ContentHash::from_sha256_digest(digest.finalize().into()));
        }
        digest.update(&buffer[..count]);
    }
}

fn read_database(path: &Path) -> io::Result<Connection> {
    let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    source
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(io::Error::other)?;
    Ok(source)
}

fn write_database(path: &Path) -> io::Result<Connection> {
    let target = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(io::Error::other)?;
    target
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(io::Error::other)?;
    target
        .pragma_update(None, "synchronous", "FULL")
        .map_err(io::Error::other)?;
    Ok(target)
}

fn copy_database(source: &Connection, target: &mut Connection) -> io::Result<()> {
    let backup = Backup::new(source, target).map_err(io::Error::other)?;
    match backup.step(-1).map_err(io::Error::other)? {
        StepResult::Done => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "SQLite backup did not complete",
        )),
    }
}

fn validate_contents(database: &Connection) -> io::Result<()> {
    let app_id: i64 = database
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(io::Error::other)?;
    let integrity: String = database
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(io::Error::other)?;
    if app_id == HULL_APPLICATION_ID && integrity == "ok" {
        return Ok(());
    }
    Err(invalid("update database is not an intact Hull Store"))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
