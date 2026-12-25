use super::*;

#[test]
fn reopening_after_reset_keeps_the_preserved_data_notice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let previous_version = BASELINE_SCHEMA_VERSION - 1;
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
    let older = BASELINE_SCHEMA_VERSION - 1;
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

fn schema_shape(connection: &Connection) -> Vec<String> {
    let mut shape = Vec::new();
    let mut tables = connection
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    for table in tables
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
    {
        let mut columns = connection
            .prepare(&format!(
                "SELECT name,type,\"notnull\",dflt_value,pk FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        let mut rows: Vec<String> = columns
            .query_map([], |row| {
                Ok(format!(
                    "{table}.{}:{}:{}:{:?}:{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows.sort();
        shape.extend(rows);
    }
    let mut indexes = connection
        .prepare("SELECT name,tbl_name FROM sqlite_master WHERE type='index' ORDER BY name")
        .unwrap();
    shape.extend(
        indexes
            .query_map([], |row| {
                Ok(format!(
                    "index {} on {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?
                ))
            })
            .unwrap()
            .map(Result::unwrap),
    );
    shape
}

#[test]
fn migration_rolls_back_foreign_key_violations() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(parent_id INTEGER REFERENCES parent(id));").unwrap();
    let error = migrate(
        &mut connection,
        &["INSERT INTO child VALUES (1)"],
        BASELINE_SCHEMA_VERSION,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        StoreError::Persistence(PersistenceError::MigrationForeignKeyViolation)
    ));
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM child", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    let enabled: bool = connection
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap();
    assert!(enabled);
}

#[test]
fn current_version_is_the_baseline_plus_one_per_migration() {
    assert_eq!(
        CURRENT_SCHEMA_VERSION,
        BASELINE_SCHEMA_VERSION + MIGRATIONS.len() as i64
    );
}

#[test]
fn baseline_plus_migrations_equals_the_fresh_install_schema() {
    let upgraded = Connection::open_in_memory().unwrap();
    upgraded
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    for step in MIGRATIONS {
        upgraded.execute_batch(step).unwrap();
    }
    let fresh = Connection::open_in_memory().unwrap();
    fresh
        .execute_batch(include_str!("../current_schema.sql"))
        .unwrap();
    assert_eq!(schema_shape(&upgraded), schema_shape(&fresh));
}

#[test]
fn instruction_warning_migration_marks_only_historical_warning_text() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("CREATE TABLE transcripts(message_json TEXT NOT NULL);")
        .unwrap();
    let stored = |text| {
        serde_json::to_string(&hull_core::Message::from_text(
            hull_core::Role::System,
            text,
        ))
        .unwrap()
    };
    connection
        .execute(
            "INSERT INTO transcripts(message_json) VALUES(?1),(?2)",
            [
                stored("Hull instruction warning: project instructions (AGENTS.md) was truncated at the combined 32 KiB (32768-byte) instruction budget. Generation uses only the retained UTF-8 prefix. Shorten the instruction files to include omitted content."),
                stored("Hull instruction warning: always write tests."),
            ],
        )
        .unwrap();
    let migration = MIGRATIONS
        .iter()
        .find(|step| step.contains("'$.diagnostic','instruction_warning'"))
        .unwrap();
    connection.execute_batch(migration).unwrap();

    let diagnostics: Vec<_> = connection
        .prepare("SELECT message_json FROM transcripts ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|json| {
            serde_json::from_str::<hull_core::Message>(&json.unwrap())
                .unwrap()
                .diagnostic()
        })
        .collect();
    assert_eq!(
        diagnostics,
        [Some(hull_core::MessageDiagnostic::InstructionWarning), None]
    );
}

#[test]
fn delivery_inheritance_backfill_marks_existing_descendants() {
    let connection = Connection::open_in_memory().unwrap();
    let backfill = MIGRATIONS
        .iter()
        .position(|step| step.contains("WITH RECURSIVE descendants(id)"))
        .unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    for step in &MIGRATIONS[..backfill] {
        connection.execute_batch(step).unwrap();
    }
    connection
        .execute_batch(
            "INSERT INTO projects(id,name,created_at,root) VALUES('project','Project','now','/project');
             INSERT INTO tasks(id,project_id,title,delivery_requested) VALUES('root','project','Root',1);
             INSERT INTO tasks(id,project_id,title,delivery_requested,origin_task) VALUES
                ('child','project','Child',0,'root'),
                ('grandchild','project','Grandchild',0,'child');",
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[backfill]).unwrap();

    let flags: Vec<(String, bool)> = connection
        .prepare("SELECT id,delivery_requested FROM tasks ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        flags,
        [
            ("child".to_owned(), true),
            ("grandchild".to_owned(), true),
            ("root".to_owned(), true),
        ]
    );
}

#[test]
fn task_rebuild_migration_preserves_preexisting_task_fields() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    // Start before `delivery_requested` exists, so the upgrade must backfill it.
    let delivery_step = MIGRATIONS
        .iter()
        .position(|step| step.contains("delivery_requested INTEGER"))
        .unwrap();
    let column_drop = MIGRATIONS
        .iter()
        .position(|step| step.contains("DROP COLUMN source_revision_json"))
        .unwrap();
    for step in &MIGRATIONS[..delivery_step] {
        connection.execute_batch(step).unwrap();
    }
    connection
        .execute(
            "INSERT INTO projects(id,name,created_at,root) VALUES('project','Project','now','/project')",
            [],
        )
        .unwrap();
    // Delivered showed the unaccepted user result and hid the team-only one.
    for (id, audience) in [("task", "user"), ("team", "team")] {
        connection
            .execute(
                "INSERT INTO tasks(
                    id,project_id,title,owner,revision_root,needs_no_answer,state,
                    outcome,done_condition,input_json,evidence_json,outcome_path_context,
                    outcome_audience,outcome_revision,outcome_source_task_id,outcome_result,
                    outcome_actor_json,outcome_declared_at
                 ) VALUES(?1,'project','title','owner',?1,1,'completed','outcome','done','[]','[]',
                          'path context',?2,1,?1,'Report','{}','now')",
                [id, audience],
            )
            .unwrap();
    }
    for step in &MIGRATIONS[delivery_step..column_drop] {
        connection.execute_batch(step).unwrap();
    }
    connection
        .execute(
            "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at)
             VALUES('run','project','task','owner','completed','route','model','now')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO task_outcome_evidence(task_id,kind,ordinal,artifact_json)
             VALUES('task','completion',0,'{}')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO seats(id,project_id,name,role,created_at,todo_source_task_id,todo_source_run_id)
             VALUES('worker','project','Worker','worker','now','task','run')",
            [],
        )
        .unwrap();

    connection
        .pragma_update(
            None,
            "user_version",
            BASELINE_SCHEMA_VERSION + column_drop as i64,
        )
        .unwrap();
    migrate(
        &mut connection,
        MIGRATIONS,
        BASELINE_SCHEMA_VERSION + column_drop as i64,
    )
    .unwrap();

    let values: (bool, String, bool, String, String) = connection
        .query_row(
            "SELECT delivery_requested,owner,needs_no_answer,outcome_path_context,done_condition
             FROM tasks WHERE id='task'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        values,
        (
            true,
            "owner".into(),
            true,
            "path context".into(),
            "done".into()
        )
    );
    let team_delivery_requested: bool = connection
        .query_row(
            "SELECT delivery_requested FROM tasks WHERE id='team'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!team_delivery_requested);
    for (table, column, value) in [
        ("runs", "task_id", "task"),
        ("task_outcome_evidence", "task_id", "task"),
        ("seats", "todo_source_task_id", "task"),
    ] {
        let count: i64 = connection
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE {column}=?1"),
                [value],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "{table} retains its task reference");
    }
    let foreign_key_violations: i64 = connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(foreign_key_violations, 0);
}

#[test]
fn migration_steps_upgrade_a_baseline_database_and_keep_its_data() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    let transaction = connection.transaction().unwrap();
    provision_hull_lead(&transaction).unwrap();
    transaction.commit().unwrap();
    connection
        .pragma_update(None, "user_version", BASELINE_SCHEMA_VERSION)
        .unwrap();

    let steps = [
        "ALTER TABLE seats ADD COLUMN nickname TEXT",
        "UPDATE seats SET nickname='first'",
    ];
    migrate(&mut connection, &steps, BASELINE_SCHEMA_VERSION).unwrap();
    let (role, nickname): (String, String) = connection
        .query_row("SELECT role,nickname FROM seats", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!((role.as_str(), nickname.as_str()), ("lead", "first"));
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, BASELINE_SCHEMA_VERSION + 2);

    // A failing step rolls back alone and leaves the version at the last good step.
    let bad = ["ALTER TABLE seats ADD COLUMN extra TEXT", "NOT SQL"];
    connection
        .pragma_update(None, "user_version", BASELINE_SCHEMA_VERSION)
        .unwrap();
    connection
        .execute_batch("ALTER TABLE seats DROP COLUMN nickname")
        .unwrap();
    assert!(migrate(&mut connection, &bad, BASELINE_SCHEMA_VERSION).is_err());
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, BASELINE_SCHEMA_VERSION + 1);
}

#[test]
fn a_database_from_a_newer_hull_is_refused_and_left_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    drop(Store::open(&path).unwrap());
    let connection = Connection::open(&path).unwrap();
    let newer = CURRENT_SCHEMA_VERSION + 1;
    connection
        .pragma_update(None, "user_version", newer)
        .unwrap();
    drop(connection);

    let error = Store::open(&path).err().unwrap();
    assert!(matches!(
        error,
        StoreError::Open(crate::StoreOpenError::NewerData { found }) if found == newer
    ));
    assert!(database_backups(&path).unwrap().is_empty());
    let connection = Connection::open(&path).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, newer);
}

#[test]
fn opening_a_baseline_database_keeps_its_data() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    let transaction = connection.transaction().unwrap();
    provision_hull_lead(&transaction).unwrap();
    transaction
        .execute("UPDATE seats SET name = 'Before upgrade'", [])
        .unwrap();
    transaction.commit().unwrap();
    connection
        .pragma_update(None, "application_id", HULL_APPLICATION_ID)
        .unwrap();
    connection
        .pragma_update(None, "user_version", BASELINE_SCHEMA_VERSION)
        .unwrap();
    drop(connection);

    let previous = directory
        .path()
        .join(format!("hull.sqlite3.pre-v{BASELINE_SCHEMA_VERSION}.bak"));
    // Older upgrade copies, oldest first, and a moved-aside database older than all of them.
    let file = |name: &str| directory.path().join(format!("hull.sqlite3.{name}.bak"));
    for (age, name) in ["v1", "pre-v100", "pre-v101", "pre-v102"]
        .iter()
        .enumerate()
    {
        std::fs::write(file(name), b"older").unwrap();
        let modified = std::time::UNIX_EPOCH + Duration::from_secs(1 + age as u64);
        File::options()
            .write(true)
            .open(file(name))
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }
    std::fs::write(&previous, b"previous backup").unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.moved_aside_as(), Some("hull.sqlite3.v1.bak"));
    drop(store);
    assert_eq!(std::fs::read(&previous).unwrap(), b"previous backup");
    assert!(file("v1").exists() && file("pre-v102").exists());
    assert!(!file("pre-v100").exists() && !file("pre-v101").exists());
    let copy = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|file| {
            let name = file.to_string_lossy();
            file != &previous && name.contains(&format!(".pre-v{BASELINE_SCHEMA_VERSION}."))
        })
        .unwrap();
    let original = Connection::open(copy).unwrap();
    let version: i64 = original
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, BASELINE_SCHEMA_VERSION);
    let seat_name = |db: &Connection| {
        db.query_row("SELECT name FROM seats", [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(seat_name(&original), "Before upgrade");
    let connection = Connection::open(&path).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!(seat_name(&connection), "Before upgrade");
    let seats: i64 = connection
        .query_row("SELECT COUNT(*) FROM seats", [], |row| row.get(0))
        .unwrap();
    assert_eq!(seats, 1);
}
