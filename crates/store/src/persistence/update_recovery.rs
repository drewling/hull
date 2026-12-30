//! Backup and restore without running the Hull schema migrator.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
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
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_FLAG_ON_CLOSE, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfoEx, FileIdInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
};

use super::{BUSY_TIMEOUT, COORDINATOR_LOCK_WAIT, HULL_APPLICATION_ID, acquire_coordinator_lock};
use crate::{DataRootGuard, prepare_data_root};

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

    /// Keep the snapshot delete-on-close until the caller durably publishes its record.
    /// The kernel closes the handle even if the updater dies without running destructors.
    ///
    /// # Errors
    /// Fails if the WAL is busy, the snapshot cannot be verified, or publication fails.
    pub fn snapshot(
        &self,
        name: &str,
        publish: impl FnOnce(ContentHash) -> io::Result<()>,
    ) -> io::Result<()> {
        self._root_guard.verify_database(DATABASE)?;
        let path = self.root.join(DATABASE);
        // SQLite cannot reopen a delete-on-close destination. With the coordinator
        // locked, flush committed WAL pages before copying the pinned database.
        let source = write_database(&path)?;
        let busy: i64 = source
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .map_err(io::Error::other)?;
        if busy != 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        validate_contents(&source)?;
        drop(source);
        let mut source = plain_file(&path)?;
        for suffix in ["-wal", "-journal"] {
            match fs::symlink_metadata(self.root.join(format!("{DATABASE}{suffix}"))) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Ok(metadata) if metadata.len() == 0 => ensure_plain(&metadata)?,
                _ => return Err(invalid("update source is not fully checkpointed")),
            }
        }
        let expected = hash_file(&mut source)?;
        source.rewind()?;
        self.write_snapshot(name, &mut source, expected, publish)
    }

    fn write_snapshot(
        &self,
        name: &str,
        source: &mut impl Read,
        expected: ContentHash,
        publish: impl FnOnce(ContentHash) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut snapshot = self._root_guard.temporary_snapshot(name)?;
        io::copy(source, &mut snapshot)?;
        snapshot.sync_all()?;
        snapshot.rewind()?;
        if hash_file(&mut snapshot)? != expected {
            return Err(invalid("incomplete update snapshot"));
        }
        publish(expected)?;
        // Clear FILE_DELETE_ON_CLOSE on this handle only. If this fails, the
        // pre-switch pending record is recoverable even without its snapshot.
        let disposition = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
        };
        // SAFETY: The live handle has DELETE access and the buffer matches FileDispositionInfoEx.
        if unsafe {
            SetFileInformationByHandle(
                snapshot.as_raw_handle(),
                FileDispositionInfoEx,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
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
        let mut pinned = plain_file(&path)?;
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
        let source = read_snapshot(&path)?;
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

fn plain_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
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

fn read_snapshot(path: &Path) -> io::Result<Connection> {
    // This hash-verified, pinned copy may retain the WAL header. Do not create
    // fresh WAL or shared-memory files beside a standalone rollback snapshot.
    let mut uri = url::Url::from_file_path(path).map_err(|()| invalid("invalid snapshot path"))?;
    uri.set_query(Some("immutable=1"));
    let source = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn unpublished_snapshot_is_removed_after_partial_write_and_process_exit() {
        const CHILD: &str = "HULL_SNAPSHOT_EXIT_FIXTURE";
        const NAME: &str = "update-01900000000070008000000000000000.sqlite";
        if let Some(directory) = std::env::var_os(CHILD) {
            let store = UpdateStore::lock(Path::new(&directory)).unwrap();
            store.snapshot(NAME, |_| std::process::exit(42)).unwrap();
            panic!("snapshot publication did not run");
        }
        let scratch = tempfile::tempdir().unwrap();
        let profile = scratch.path().join("profile");
        let guard = prepare_data_root(&profile).unwrap();
        let directory = guard.try_clone_directory().unwrap();
        for name in [DATABASE, "hull.sqlite.lock"] {
            drop(crate::create_private_staging_file(&directory, name).unwrap());
        }
        drop(crate::Store::open(profile.join(DATABASE)).unwrap());
        for name in ["hull.sqlite-shm", "hull.sqlite-wal"] {
            if !profile.join(name).exists() {
                drop(crate::create_private_staging_file(&directory, name).unwrap());
            }
        }
        let unrelated = profile.join("update-01900000000070008000000000000001.sqlite");
        fs::write(&unrelated, b"unrelated").unwrap();
        let store = UpdateStore::lock(&profile).unwrap();
        let short = store.write_snapshot(
            NAME,
            &mut &b"partial"[..],
            ContentHash::sha256(b"complete"),
            |_| panic!("published a partial snapshot"),
        );
        assert_eq!(short.unwrap_err().kind(), io::ErrorKind::InvalidData);
        drop(store);
        assert!(!profile.join(NAME).exists());
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env(CHILD, &profile)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        let restarted = UpdateStore::lock(&profile).unwrap();
        assert!(!profile.join(NAME).exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        fs::write(profile.join(NAME), b"changed").unwrap();
        let collision =
            restarted.write_snapshot(NAME, &mut &b"new"[..], ContentHash::sha256(b"new"), |_| {
                panic!("overwrote an existing file")
            });
        assert_eq!(collision.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(profile.join(NAME)).unwrap(), b"changed");
    }
}
