use hull_store::{Store, StoreError};
use std::{env, process::Command, time::Duration};
use tempfile::TempDir;

const DATABASE: &str = "HULL_STORE_COORDINATOR_DATABASE";

#[test]
fn coordinator_child() {
    let Ok(database) = env::var(DATABASE) else {
        return;
    };
    assert!(matches!(
        Store::open_with_lock_wait(database, Duration::ZERO),
        Err(StoreError::CoordinatorAlreadyRunning)
    ));
    println!("coordinator exclusion checked");
}

#[test]
fn second_process_cannot_open_an_active_store() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator.sqlite3");
    let _store = Store::open(&database).unwrap();
    assert!(matches!(
        Store::open_with_lock_wait(&database, Duration::ZERO),
        Err(StoreError::CoordinatorAlreadyRunning)
    ));

    let output = Command::new(env::current_exe().unwrap())
        .arg("--exact")
        .arg("coordinator_child")
        .arg("--nocapture")
        .env(DATABASE, &database)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("coordinator exclusion checked"));
}

#[cfg(unix)]
#[test]
fn database_symlink_cannot_bypass_an_active_store() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator.sqlite3");
    let alias = directory.path().join("alias.sqlite3");
    let _store = Store::open(&database).unwrap();
    std::os::unix::fs::symlink(&database, &alias).unwrap();

    let output = Command::new(env::current_exe().unwrap())
        .arg("--exact")
        .arg("coordinator_child")
        .arg("--nocapture")
        .env(DATABASE, &alias)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("coordinator exclusion checked"));
}
