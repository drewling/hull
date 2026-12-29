#![cfg(windows)]

use std::fs;

use hull_runtime::update::windows_transaction::{Recovery, Transaction};

#[test]
fn managed_launch_recovers_an_interrupted_slot_switch_with_its_bound_profile() {
    for activated in [false, true] {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("managed");
        let profile = scratch.path().join("bound profile");
        let working = scratch.path().join("working");
        for dir in [&root, &profile, &working] {
            hull_store::prepare_data_root(dir)
                .unwrap()
                .verify_private()
                .unwrap();
        }
        let profile_directory = hull_store::prepare_data_root(&profile).unwrap();
        for name in ["hull.sqlite", "hull.sqlite.lock"] {
            drop(
                hull_store::create_private_staging_file(
                    &profile_directory.try_clone_directory().unwrap(),
                    name,
                )
                .unwrap(),
            );
        }
        drop(hull_store::Store::open(profile.join("hull.sqlite")).unwrap());
        // SQLite opens its shared-memory sidecar while snapshotting the WAL database.
        // Precreate it with the profile ACL because elevated CI runners can otherwise
        // assign Administrators as the owner of a newly created SQLite sidecar.
        if !profile.join("hull.sqlite-shm").exists() {
            drop(
                hull_store::create_private_staging_file(
                    &profile_directory.try_clone_directory().unwrap(),
                    "hull.sqlite-shm",
                )
                .unwrap(),
            );
        }
        fs::create_dir(root.join("installed")).unwrap();
        fs::write(root.join("installed/hull-app.exe"), b"original").unwrap();
        fs::create_dir(root.join("staged")).unwrap();
        fs::write(root.join("staged/hull-app.exe"), b"candidate").unwrap();

        let transaction = Transaction::open_for_profile(&root, &profile, &working).unwrap();
        transaction.begin_with_store().unwrap();
        transaction.retire_installed().unwrap();
        if activated {
            transaction.activate_staged().unwrap();
        }
        drop(transaction);

        assert_eq!(
            Transaction::recover_for_managed_launch(&root).unwrap(),
            (Recovery::Restored, Some(profile.canonicalize().unwrap()))
        );
        assert_eq!(
            fs::read(root.join("installed/hull-app.exe")).unwrap(),
            b"original"
        );
        assert!(!root.join("update.pending").exists());
        assert_eq!(
            Transaction::recover_for_managed_launch(&root).unwrap(),
            (Recovery::NoUpdate, None)
        );
    }
}
