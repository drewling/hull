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
pub(super) struct DatabaseRecord {
    snapshot_id: Uuid,
    root_identity: (u64, [u8; 16]),
    pub(super) digest: ContentHash,
    profile: PathBuf,
    working_dir: PathBuf,
}

fn snapshot_name(id: Uuid) -> String {
    format!("update-{}.sqlite", id.simple())
}

impl DatabaseRecord {
    pub(super) fn snapshot_name(&self) -> String {
        snapshot_name(self.snapshot_id)
    }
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
        self.publish_snapshot(Uuid::now_v7())
    }

    fn publish_snapshot(&self, snapshot_id: Uuid) -> io::Result<()> {
        let store = UpdateStore::lock(&self.profile)?;
        let record = DatabaseRecord {
            snapshot_id,
            root_identity: store.root_identity()?,
            digest: store.snapshot(&snapshot_name(snapshot_id))?,
            profile: self.profile.clone(),
            working_dir: self.working_dir.clone(),
        };
        if let Err(error) = self.publish_record(&record) {
            if let Err(cleanup) = store.discard_snapshot(&record.snapshot_name(), &record.digest) {
                tracing::warn!(%cleanup, "could not remove unpublished Windows update snapshot");
            }
            return Err(error);
        }
        Ok(())
    }

    fn publish_record(&self, record: &DatabaseRecord) -> io::Result<()> {
        let temporary_name = format!("update-{}.pending", record.snapshot_id.simple());
        let mut temporary = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.root.join(&temporary_name))?;
        serde_json::to_writer(&mut temporary, record)?;
        temporary.flush()?;
        temporary.sync_all()?;
        drop(temporary);
        self.rename(&temporary_name, PENDING)
    }

    pub(super) fn pending_store(&self) -> io::Result<Option<(UpdateStore, DatabaseRecord)>> {
        let Some(record) = self.database_record(PENDING)? else {
            return Ok(None);
        };
        let store = UpdateStore::lock(&self.profile)?;
        if record.profile != self.profile || store.root_identity()? != record.root_identity {
            return Err(invalid("update data root no longer matches its snapshot"));
        }
        Ok(Some((store, record)))
    }

    pub(super) fn pending_profile(&self) -> io::Result<Option<PathBuf>> {
        self.database_record(PENDING)?.map_or(Ok(None), |record| {
            if !record.profile.is_absolute() || !record.working_dir.is_absolute() {
                return Err(invalid("update profile binding is invalid"));
            }
            Ok(Some(record.profile))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::windows_transaction::{INSTALLED, STAGED, profile_tests::private_database};
    use std::fs;

    #[test]
    fn failed_publication_discards_only_its_own_snapshot() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("managed");
        let profile = scratch.path().join("profile");
        hull_store::prepare_data_root(&root).unwrap();
        private_database(&profile);
        let transaction = Transaction::open_for_profile(&root, &profile, &profile).unwrap();
        let id = Uuid::now_v7();
        let existing = root.join(format!("update-{}.pending", id.simple()));
        fs::write(&existing, b"occupied").unwrap();
        let unrelated = profile.join(snapshot_name(Uuid::now_v7()));
        fs::write(&unrelated, b"unrelated").unwrap();
        assert_eq!(
            transaction.publish_snapshot(id).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!profile.join(snapshot_name(id)).exists());
        assert_eq!(fs::read(existing).unwrap(), b"occupied");
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        assert!(!root.join(PENDING).exists());
    }

    #[test]
    fn rollback_never_deletes_a_changed_snapshot_and_can_resume_after_deletion() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("managed");
        let profile = scratch.path().join("profile");
        hull_store::prepare_data_root(&root).unwrap();
        private_database(&profile);
        fs::create_dir(root.join(INSTALLED)).unwrap();
        fs::create_dir(root.join(STAGED)).unwrap();
        let transaction = Transaction::open_for_profile(&root, &profile, &profile).unwrap();
        transaction.begin_with_store().unwrap();
        let record = transaction.database_record(PENDING).unwrap().unwrap();
        let snapshot = profile.join(record.snapshot_name());
        fs::write(&snapshot, b"changed").unwrap();
        assert!(transaction.recover().is_err());
        assert_eq!(fs::read(&snapshot).unwrap(), b"changed");
        assert!(root.join(PENDING).is_file());
        fs::remove_file(snapshot).unwrap();
        assert_eq!(
            transaction.recover().unwrap(),
            super::super::Recovery::Restored
        );
        assert!(!root.join(PENDING).exists());
    }
}
