use super::*;

#[test]
fn reopening_after_reset_keeps_the_preserved_data_notice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let previous_version = CURRENT_SCHEMA_VERSION - 1;
    let backup_name = format!("hull.sqlite3.v{previous_version}.bak");
    let backup = directory.path().join(&backup_name);
    std::fs::write(&backup, b"preserved database").unwrap();
    std::fs::File::create(&path).unwrap();

    let store = Store::open(&path).unwrap();
    assert_eq!(store.moved_aside_as(), Some(backup_name.as_str()));
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.moved_aside_as(), Some(backup_name.as_str()));
    assert_eq!(std::fs::read(backup).unwrap(), b"preserved database");
}

#[test]
fn fresh_store_provisions_one_stable_project_free_hull_lead() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let hull_lead_id = hull_core::SeatId::HULL_LEAD.to_string();

    let first_store = Store::open(&path).unwrap();
    let first_connection = Connection::open(&path).unwrap();
    let first_row: (Option<String>, String, String, String) = first_connection
        .query_row(
            "SELECT project_id,name,role,created_at FROM seats WHERE id=?1",
            [&hull_lead_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(first_row.0, None);
    assert_eq!(first_row.1, "Hull");
    assert_eq!(first_row.2, "lead");
    drop(first_connection);
    drop(first_store);

    let second_store = Store::open(&path).unwrap();
    let second_connection = Connection::open(&path).unwrap();
    let (row_count, second_row): (i64, (Option<String>, String, String, String)) =
        second_connection
            .query_row(
                "SELECT COUNT(*), MIN(project_id), MIN(name), MIN(role), MIN(created_at) FROM seats WHERE id=?1",
                [&hull_lead_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?),
                    ))
                },
            )
            .unwrap();
    assert_eq!(row_count, 1);
    assert_eq!(second_row, first_row);
    drop(second_connection);
    drop(second_store);
}

#[test]
fn bootstrap_resolves_the_project_free_lead_without_a_fixed_uuid() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    drop(Store::open(&path).unwrap());
    let replacement = SeatId::new();
    let connection = Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
            [replacement.to_string()],
        )
        .unwrap();
    drop(connection);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.hull_seat_id(), replacement);
}

#[test]
fn bootstrap_rejects_missing_hull_lead_without_replacing_data() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    drop(Store::open(&path).unwrap());
    let connection = Connection::open(&path).unwrap();
    connection
        .execute(
            "DELETE FROM seats WHERE project_id IS NULL AND role='lead'",
            [],
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord
        ))
    ));
    let connection = Connection::open(&path).unwrap();
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM seats WHERE project_id IS NULL AND role='lead'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn project_free_hull_lead_is_unique() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    drop(Store::open(&path).unwrap());
    let connection = Connection::open(&path).unwrap();
    assert!(connection.execute(
        "INSERT INTO seats(id, project_id, name, role, created_at) VALUES(?1, NULL, 'Duplicate', 'lead', ?2)",
        rusqlite::params![SeatId::new().to_string(), hull_core::Timestamp::now().to_string()],
    ).is_err());
    drop(connection);
    assert!(Store::open(&path).is_ok());
}

#[test]
fn second_store_writer_fails_closed_until_coordinator_lock_is_released() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let first_store = Store::open(&path).unwrap();

    let Err(error) = Store::open_with_lock_wait(&path, Duration::ZERO) else {
        panic!("a second Store writer must not open the same data folder");
    };
    assert!(matches!(
        error,
        StoreError::Open(crate::StoreOpenError::CoordinatorAlreadyRunning)
    ));

    drop(first_store);
    let reopened = Store::open_with_lock_wait(&path, Duration::ZERO);
    assert!(reopened.is_ok());
}

/// Leaves a Hull database at `older` whose newest commit lives only in the WAL.
fn leave_uncheckpointed_older_database(path: &Path, older: i64) {
    let connection = Connection::open(path).unwrap();
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
             CREATE TABLE preserved_data(value TEXT); INSERT INTO preserved_data VALUES('keep');
             CREATE TABLE project_mutation_snapshots(before_bytes BLOB);
             INSERT INTO project_mutation_snapshots VALUES(X'0068ff');
             CREATE TABLE decisions(snapshot_json TEXT, answer_command_json TEXT, override_reasons_json TEXT);
             INSERT INTO decisions VALUES('{\"request\":\"question\"}', '{\"answer\":\"yes\"}', '[\"reason\"]');",
        )
        .unwrap();
    connection
        .pragma_update(None, "application_id", HULL_APPLICATION_ID)
        .unwrap();
    connection
        .pragma_update(None, "user_version", older)
        .unwrap();
    // Closing the last connection would checkpoint the WAL into the main file.
    std::mem::forget(connection);
}

#[test]
fn reset_moves_the_old_database_and_its_wal_to_a_versioned_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let older = CURRENT_SCHEMA_VERSION - 1;
    leave_uncheckpointed_older_database(&path, older);

    let store = Store::open(&path).unwrap();
    let backup_name = format!("hull.sqlite3.v{older}.bak");
    assert_eq!(store.moved_aside_as(), Some(backup_name.as_str()));
    drop(store);
    let backup = Connection::open(directory.path().join(backup_name)).unwrap();
    let kept: String = backup
        .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, "keep");
    let snapshot: Vec<u8> = backup
        .query_row(
            "SELECT before_bytes FROM project_mutation_snapshots",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(snapshot, b"\0h\xff");
    let decision: (String, String, String) = backup
        .query_row(
            "SELECT snapshot_json,answer_command_json,override_reasons_json FROM decisions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        decision,
        (
            "{\"request\":\"question\"}".into(),
            "{\"answer\":\"yes\"}".into(),
            "[\"reason\"]".into()
        )
    );
}

#[test]
fn sidecar_backup_collision_leaves_originals_and_allows_retry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let wal = directory.path().join("hull.sqlite3-wal");
    let shm = directory.path().join("hull.sqlite3-shm");
    let backup = directory.path().join("hull.sqlite3.v76.bak");
    let backup_wal = directory.path().join("hull.sqlite3.v76.bak-wal");
    let backup_shm = directory.path().join("hull.sqlite3.v76.bak-shm");
    std::fs::write(&path, b"database").unwrap();
    std::fs::write(&wal, b"wal").unwrap();
    std::fs::write(&shm, b"shm").unwrap();
    std::fs::write(&backup_shm, b"earlier backup").unwrap();

    assert!(move_database_aside(&path, 76).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"database");
    assert_eq!(std::fs::read(&wal).unwrap(), b"wal");
    assert_eq!(std::fs::read(&shm).unwrap(), b"shm");
    assert_eq!(std::fs::read(&backup_shm).unwrap(), b"earlier backup");
    assert!(!backup.exists());
    assert!(!backup_wal.exists());

    std::fs::remove_file(&backup_shm).unwrap();
    assert_eq!(
        move_database_aside(&path, 76).unwrap(),
        "hull.sqlite3.v76.bak"
    );
    assert_eq!(std::fs::read(backup).unwrap(), b"database");
    assert_eq!(std::fs::read(backup_wal).unwrap(), b"wal");
    assert_eq!(std::fs::read(backup_shm).unwrap(), b"shm");
}

#[test]
fn interrupted_sidecar_removal_restores_originals_before_retry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let wal = directory.path().join("hull.sqlite3-wal");
    let shm = directory.path().join("hull.sqlite3-shm");
    let backup = directory.path().join("hull.sqlite3.v76.bak");
    let backup_wal = directory.path().join("hull.sqlite3.v76.bak-wal");
    let backup_shm = directory.path().join("hull.sqlite3.v76.bak-shm");
    std::fs::write(&backup, b"database").unwrap();
    std::fs::write(&backup_wal, b"wal").unwrap();
    std::fs::write(&backup_shm, b"shm").unwrap();
    std::fs::hard_link(&backup_shm, &shm).unwrap();
    let sidecars = [(wal.clone(), backup_wal), (shm.clone(), backup_shm)];

    restore_database(&path, &backup, &sidecars).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"database");
    assert_eq!(std::fs::read(&wal).unwrap(), b"wal");
    assert_eq!(std::fs::read(&shm).unwrap(), b"shm");
    assert_eq!(
        move_database_aside(&path, 76).unwrap(),
        "hull.sqlite3.v76.bak"
    );
}

#[test]
fn orphaned_sidecars_block_fresh_store_until_recovered() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let wal = directory.path().join("hull.sqlite3-wal");
    std::fs::write(&wal, b"preserved wal").unwrap();

    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Persistence(crate::PersistenceError::Io(_)))
    ));
    assert!(!path.exists());
    assert_eq!(std::fs::read(&wal).unwrap(), b"preserved wal");
    std::fs::remove_file(wal).unwrap();
    assert!(Store::open(path).is_ok());
}

#[test]
fn orphaned_backup_blocks_a_fresh_store_when_no_sidecars_remain() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let backup = directory.path().join("hull.sqlite3.v76.bak");
    std::fs::write(&backup, b"preserved database").unwrap();

    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Persistence(crate::PersistenceError::Io(_)))
    ));
    assert!(!path.exists());
    assert_eq!(std::fs::read(backup).unwrap(), b"preserved database");
}
