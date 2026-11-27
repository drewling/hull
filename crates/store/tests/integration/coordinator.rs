use hull_store::{Store, StoreError};
use std::{env, process::Command};
use tempfile::TempDir;

const DATABASE: &str = "HULL_STORE_COORDINATOR_DATABASE";

#[test]
fn coordinator_child() {
    let Ok(database) = env::var(DATABASE) else {
        return;
    };
    assert!(matches!(
        Store::open(database),
        Err(StoreError::Open(
            hull_store::StoreOpenError::CoordinatorAlreadyRunning
        ))
    ));
    println!("coordinator exclusion checked");
}

#[test]
fn second_process_cannot_open_an_active_store() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("coordinator.sqlite3");
    let _store = Store::open(&database).unwrap();
    assert!(matches!(
        Store::open(&database),
        Err(StoreError::Open(
            hull_store::StoreOpenError::CoordinatorAlreadyRunning
        ))
    ));

    let output = Command::new(env::current_exe().unwrap())
        .arg("--exact")
        .arg("coordinator::coordinator_child")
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
