use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
};

use hull_core::ContentHash;
use hull_store::update_recovery::UpdateStore;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

use super::{CONFIRMED, PENDING, RETIRING, Transaction, invalid};

// Two canonical Windows paths can each approach the extended path limit.
const MAX_RECORD_BYTES: u64 = 128 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DatabaseRecord {
    snapshot_id: Uuid,
    root_identity: (u64, [u8; 16]),
    digest: ContentHash,
    profile: PathBuf,
    working_dir: PathBuf,
}

fn snapshot_name(id: Uuid) -> String {
    format!("update-{}.sqlite", id.simple())
}

impl Transaction {
    /// Takes a durable snapshot of the bound Store and publishes the pending record.
    ///
    /// # Errors
    /// Returns an error if the Store cannot be snapshotted or an update is already pending.
    pub fn begin_with_store(&self) -> io::Result<()> {
        self.expect_layout([true, true, false])?;
        if self.marker(PENDING)? || self.marker(CONFIRMED)? || self.has_slot(RETIRING)? {
            return Err(invalid("an update record already exists"));
        }
        let store = UpdateStore::lock(&self.profile)?;
        let snapshot_id = Uuid::now_v7();
        let record = DatabaseRecord {
            snapshot_id,
            root_identity: store.root_identity()?,
            digest: store.snapshot(&snapshot_name(snapshot_id))?,
            profile: self.profile.clone(),
            working_dir: self.working_dir.clone(),
        };
        let temporary_name = format!("update-{}.pending", snapshot_id.simple());
        let mut temporary = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.root.join(&temporary_name))?;
        serde_json::to_writer(&mut temporary, &record)?;
        temporary.flush()?;
        temporary.sync_all()?;
        drop(temporary);
        self.rename(&temporary_name, PENDING)
    }

    pub(super) fn restore_pending_store(&self) -> io::Result<Option<UpdateStore>> {
        let Some(record) = self.database_record(PENDING)? else {
            return Ok(None);
        };
        let store = UpdateStore::lock(&self.profile)?;
        if store.root_identity()? != record.root_identity {
            return Err(invalid("update data root no longer matches its snapshot"));
        }
        store.restore(&snapshot_name(record.snapshot_id), &record.digest)?;
        Ok(Some(store))
    }

    pub(super) fn pending_binding(&self) -> io::Result<Option<(PathBuf, PathBuf)>> {
        self.database_record(PENDING)?.map_or(Ok(None), |record| {
            if !record.profile.is_absolute() || !record.working_dir.is_absolute() {
                return Err(invalid("update profile binding is invalid"));
            }
            Ok(Some((record.profile, record.working_dir)))
        })
    }

    // Only a retired record for this pinned profile can nominate a snapshot for deletion.
    pub(super) fn prune_snapshot(&self, archive: &str) -> io::Result<()> {
        let Some(old) = self.database_record(&format!("{archive}/{CONFIRMED}"))? else {
            return Ok(());
        };
        let current = self
            .database_record(CONFIRMED)?
            .ok_or_else(|| invalid("missing active rollback record"))?;
        if self._profile_guard.is_none()
            || old.profile != self.profile
            || current.profile != self.profile
            || current.root_identity != old.root_identity
            || current.snapshot_id == old.snapshot_id
        {
            return Err(invalid(
                "rollback snapshot does not belong to the retired profile",
            ));
        }
        match std::fs::remove_file(self.profile.join(snapshot_name(old.snapshot_id))) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn database_record(&self, name: &str) -> io::Result<Option<DatabaseRecord>> {
        let input = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.root.join(name))?;
        let mut content = Vec::new();
        input.take(MAX_RECORD_BYTES + 1).read_to_end(&mut content)?;
        if content.is_empty() {
            return Ok(None);
        }
        if content.len() as u64 > MAX_RECORD_BYTES {
            return Err(invalid("update database record is too large"));
        }
        let record: DatabaseRecord = serde_json::from_slice(&content)?;
        Ok(Some(record))
    }
}
