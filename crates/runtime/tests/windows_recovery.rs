#![cfg(windows)]

use std::fs;

use hull_runtime::update::windows_transaction::{Recovery, Transaction};

#[test]
fn managed_launch_recovers_an_interrupted_slot_switch_with_its_bound_profile() {
    for (retired, activated) in [(false, false), (true, false), (true, true)] {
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
        // SQLite can open both WAL sidecars while snapshotting. Elevated CI runners
        // otherwise assign Administrators as the owner of new sidecar files.
        for name in ["hull.sqlite-shm", "hull.sqlite-wal"] {
            if !profile.join(name).exists() {
                drop(
                    hull_store::create_private_staging_file(
                        &profile_directory.try_clone_directory().unwrap(),
                        name,
                    )
                    .unwrap(),
                );
            }
        }
        // Junctions are common inside checkouts. They are not part of update state.
        let worktrees = profile.join("worktrees");
        fs::create_dir(&worktrees).unwrap();
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J", "dependency", ".."])
                .current_dir(&worktrees)
                .status()
                .unwrap()
                .success()
        );
        fs::create_dir(root.join("installed")).unwrap();
        fs::write(root.join("installed/hull-app.exe"), b"original").unwrap();
        fs::create_dir(root.join("staged")).unwrap();
        fs::write(root.join("staged/hull-app.exe"), b"candidate").unwrap();

        let transaction = Transaction::open_for_profile(&root, &profile, &working).unwrap();
        transaction.begin_with_store().unwrap();
        let snapshot = fs::read_dir(&profile)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("update-")
                    && path.extension().is_some_and(|ext| ext == "sqlite")
            })
            .unwrap();
        if retired {
            transaction.retire_installed().unwrap();
        }
        if activated {
            transaction.activate_staged().unwrap();
        }
        drop(transaction);
        fs::remove_dir(&working).unwrap();

        assert_eq!(
            Transaction::recover_for_managed_launch(&root).unwrap(),
            (Recovery::Restored, Some(profile.canonicalize().unwrap()))
        );
        assert_eq!(
            fs::read(root.join("installed/hull-app.exe")).unwrap(),
            b"original"
        );
        assert!(!working.exists());
        assert!(!snapshot.exists());
        assert!(!root.join("update.pending").exists());
        assert_eq!(
            Transaction::recover_for_managed_launch(&root).unwrap(),
            (Recovery::NoUpdate, None)
        );
    }
}
