use std::{io, path::PathBuf};

use super::{CONFIRMED, INSTALLED, PENDING, PREVIOUS, RETIRING, STAGED, Transaction, invalid};

const RETIRING_INSTALLATION: &str = "update.retiring/previous";
const RETIRING_RECORD: &str = "update.retiring/update.confirmed";

impl Transaction {
    /// Retains the preceding installation and rollback record while freeing the update slots.
    /// Invoke after the replacement runtime has attached and is running successfully.
    /// An interruption leaves the pair in the retirement directory for the next call to resume.
    ///
    /// # Errors
    /// Returns an error if a transaction is incomplete or the root cannot be archived safely.
    pub fn archive_confirmed(&self) -> io::Result<Option<PathBuf>> {
        let confirmed = self.marker(CONFIRMED)?;
        let retiring = self.has_slot(RETIRING)?;
        if !confirmed && !retiring {
            return Ok(None);
        }
        if self.marker(PENDING)? || self.has_slot(STAGED)? || !self.has_slot(INSTALLED)? {
            return Err(invalid("cannot archive an incomplete Windows update"));
        }
        let root = hull_store::prepare_data_root(&self.root)?;
        root.verify_private()?;
        let previous = self.has_slot(PREVIOUS)?;
        let archived_previous = self.has_slot(RETIRING_INSTALLATION)?;
        let archived_record = self.marker(RETIRING_RECORD)?;
        if previous == archived_previous
            || confirmed == archived_record
            || (archived_record && !archived_previous)
        {
            return Err(invalid("unexpected Windows update retirement layout"));
        }
        if !retiring {
            hull_store::create_private_staging_directory(&root.try_clone_directory()?, RETIRING)?;
        }
        let retirement = hull_store::prepare_data_root(&self.root.join(RETIRING))?;
        retirement.verify_private()?;
        if previous {
            self.rename(PREVIOUS, RETIRING_INSTALLATION)?;
        }
        if confirmed {
            self.rename(CONFIRMED, RETIRING_RECORD)?;
        }
        drop(retirement);
        let name = format!("update-retained-{}", uuid::Uuid::now_v7().simple());
        self.rename(RETIRING, &name)?;
        Ok(Some(self.root.join(name)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    fn payload(dir: &Path, version: &str) {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("hull-app.exe"), version).unwrap();
    }

    fn switch(transaction: &Transaction, version: &str) {
        payload(&transaction.root.join(STAGED), version);
        transaction.begin().unwrap();
        transaction.retire_installed().unwrap();
        transaction.activate_staged().unwrap();
        transaction.confirm().unwrap();
    }

    fn contents(dir: &Path) -> String {
        fs::read_to_string(dir.join("hull-app.exe")).unwrap()
    }

    fn installation() -> (tempfile::TempDir, PathBuf) {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("update");
        hull_store::prepare_data_root(&root)
            .unwrap()
            .verify_private()
            .unwrap();
        payload(&root.join(INSTALLED), "first");
        (scratch, root)
    }

    #[test]
    fn archives_the_rollback_pair_and_accepts_a_second_update() {
        let (_scratch, root) = installation();
        let transaction = Transaction::open(&root).unwrap();
        switch(&transaction, "second");
        fs::write(root.join(CONFIRMED), b"first backup record").unwrap();
        let first = transaction.archive_confirmed().unwrap().unwrap();
        assert_eq!(contents(&first.join(PREVIOUS)), "first");
        assert_eq!(
            fs::read(first.join(CONFIRMED)).unwrap(),
            b"first backup record"
        );
        assert!(transaction.archive_confirmed().unwrap().is_none());
        assert_eq!(
            transaction.recover().unwrap(),
            super::super::Recovery::NoUpdate
        );
        switch(&transaction, "third");
        let second = transaction.archive_confirmed().unwrap().unwrap();
        assert_ne!(first, second);
        assert_eq!(contents(&first.join(PREVIOUS)), "first");
        assert_eq!(contents(&second.join(PREVIOUS)), "second");
        assert_eq!(contents(&root.join(INSTALLED)), "third");
        assert!(!root.join(RETIRING).exists());
    }

    #[test]
    fn recovery_finishes_retirement_after_each_interrupted_move() {
        for interrupted_after in 0..3 {
            let (_scratch, root) = installation();
            let transaction = Transaction::open(&root).unwrap();
            switch(&transaction, "second");
            fs::write(root.join(CONFIRMED), b"backup record").unwrap();
            let private = hull_store::prepare_data_root(&root).unwrap();
            hull_store::create_private_staging_directory(
                &private.try_clone_directory().unwrap(),
                RETIRING,
            )
            .unwrap();
            if interrupted_after >= 1 {
                transaction.rename(PREVIOUS, RETIRING_INSTALLATION).unwrap();
            }
            if interrupted_after == 2 {
                transaction.rename(CONFIRMED, RETIRING_RECORD).unwrap();
            }
            drop(private);
            drop(transaction);
            let resumed = Transaction::open(&root).unwrap();
            assert_eq!(resumed.recover().unwrap(), super::super::Recovery::NoUpdate);
            assert!(!root.join(RETIRING).exists());
            let archives = fs::read_dir(&root)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with("update-retained-")
                })
                .collect::<Vec<_>>();
            assert_eq!(archives.len(), 1);
            assert_eq!(contents(&archives[0].join(PREVIOUS)), "first");
            assert_eq!(
                fs::read(archives[0].join(CONFIRMED)).unwrap(),
                b"backup record"
            );
            assert_eq!(contents(&root.join(INSTALLED)), "second");
        }
    }
}
