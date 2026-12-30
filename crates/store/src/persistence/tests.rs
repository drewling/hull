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
fn bootstrap_provisions_one_project_free_hull_lead_and_resolves_it_without_a_fixed_uuid() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let lead = || {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*),MIN(id),MIN(project_id),MIN(name),MIN(created_at) FROM seats
                 WHERE project_id IS NULL AND role='lead'",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .unwrap()
    };
    drop(Store::open(&path).unwrap());
    let first = lead();
    assert_eq!(
        (first.0, first.1.as_str(), &first.2, first.3.as_str()),
        (1, &*SeatId::HULL_LEAD.to_string(), &None, "Hull")
    );
    drop(Store::open(&path).unwrap());
    assert_eq!(lead(), first);

    let replacement = SeatId::new();
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
            [replacement.to_string()],
        )
        .unwrap();
    assert_eq!(Store::open(&path).unwrap().hull_seat_id(), replacement);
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
    // Leave crash-recovery data in the WAL without holding Windows file handles open.
    connection
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
}

#[test]
fn reset_moves_the_old_database_and_its_wal_to_a_versioned_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let older = BASELINE_SCHEMA_VERSION - 1;
    leave_uncheckpointed_older_database(&path, older);
    assert!(directory.path().join("hull.sqlite3-wal").is_file());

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

/// The database, WAL and shared-memory paths named after `name`.
fn database_files(directory: &Path, name: &str) -> [std::path::PathBuf; 3] {
    ["", "-wal", "-shm"].map(|suffix| directory.join(format!("{name}{suffix}")))
}

#[test]
fn sidecar_backup_collision_leaves_originals_and_allows_retry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let [_, wal, shm] = database_files(directory.path(), "hull.sqlite3");
    let [backup, backup_wal, backup_shm] = database_files(directory.path(), "hull.sqlite3.v76.bak");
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
    let [_, wal, shm] = database_files(directory.path(), "hull.sqlite3");
    let [backup, backup_wal, backup_shm] = database_files(directory.path(), "hull.sqlite3.v76.bak");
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
fn an_orphaned_sidecar_or_backup_blocks_a_fresh_store_until_recovered() {
    for orphan in ["hull.sqlite3-wal", "hull.sqlite3.v76.bak"] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let orphan = directory.path().join(orphan);
        std::fs::write(&orphan, b"preserved").unwrap();

        assert!(matches!(
            Store::open(&path),
            Err(StoreError::Persistence(crate::PersistenceError::Io(_)))
        ));
        assert!(!path.exists());
        assert_eq!(std::fs::read(&orphan).unwrap(), b"preserved");
        std::fs::remove_file(orphan).unwrap();
        assert!(Store::open(path).is_ok());
    }
}

fn version_of(connection: &Connection) -> i64 {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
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

/// A database from before requests had a status keeps its open requests, saved messages, wakes
/// and Delivered work, and still owes the answers a finished turn had not sent.
#[test]
fn request_status_migration_keeps_open_work_and_owed_answers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    let step = MIGRATIONS
        .iter()
        .position(|step| step.contains("ADD COLUMN reply TEXT"))
        .unwrap();
    migrate(
        &mut connection,
        &MIGRATIONS[..step],
        BASELINE_SCHEMA_VERSION,
    )
    .unwrap();
    let transaction = connection.transaction().unwrap();
    provision_hull_lead(&transaction).unwrap();
    transaction.commit().unwrap();
    let project = hull_core::ProjectId::new();
    let [lead, worker] = [SeatId::new(), SeatId::new()];
    let hull = SeatId::HULL_LEAD;
    let tasks: [hull_core::TaskId; 9] = std::array::from_fn(|_| hull_core::TaskId::new());
    let [
        queued,
        asked,
        passed_on,
        finished,
        delivered,
        broke,
        one_way,
        stale,
        orphan,
    ] = tasks;
    let runs: [hull_core::RunId; 5] = std::array::from_fn(|_| hull_core::RunId::new());
    let [asked_run, finished_run, delivered_run, broke_run, stale_run] = runs;
    let reply = hull_core::MessageId::new();
    // A routine run still waiting to start.
    let routine_input = serde_json::to_string(&[hull_core::Message::from_text(
        hull_core::Role::User,
        "Count the beds",
    )])
    .unwrap();
    connection
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,root) VALUES('{project}','Project','now','/project');
             INSERT INTO seats(id,project_id,name,role,created_at) VALUES
                 ('{lead}','{project}','Lead','lead','now'),('{worker}','{project}','Worker','worker','now');"
        ))
        .unwrap();
    for (task, owner, requester, state, one_way_work) in [
        (queued, worker, lead, "pending", 0),
        (asked, lead, hull, "pending", 0),
        (passed_on, worker, lead, "pending", 0),
        (finished, worker, hull, "completed", 0),
        (delivered, worker, hull, "completed", 0),
        (broke, worker, hull, "pending", 0),
        (one_way, worker, lead, "pending", 1),
        // Work passed on that never came back, which the previous build left unanswered.
        (stale, worker, hull, "pending", 0),
        (orphan, lead, worker, "pending", 0),
    ] {
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,title,owner,requester_seat,state,needs_no_answer,
                     outcome,input_json,delivery_requested)
                 VALUES(?1,?2,'Work',?3,?4,?5,?6,'Count','[]',1)",
                rusqlite::params![
                    task.to_string(),
                    project.to_string(),
                    owner.to_string(),
                    requester.to_string(),
                    state,
                    one_way_work
                ],
            )
            .unwrap();
    }
    for (run, task, seat, state, error) in [
        (asked_run, asked, lead, "completed", None),
        (finished_run, finished, worker, "completed", None),
        (delivered_run, delivered, worker, "completed", None),
        (broke_run, broke, worker, "failed", Some("No route.")),
        (stale_run, stale, worker, "completed", None),
    ] {
        connection
            .execute(
                "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,error)
                 VALUES(?1,?2,?3,?4,?5,'route','model','now',?6)",
                rusqlite::params![
                    run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    seat.to_string(),
                    state,
                    error
                ],
            )
            .unwrap();
    }
    connection
        .execute_batch(&format!(
            "UPDATE tasks SET origin_task='{asked}',requester_run='{asked_run}' WHERE id='{passed_on}';
             UPDATE tasks SET origin_task='{stale}',requester_run='{stale_run}' WHERE id='{orphan}';
             UPDATE tasks SET reply_message_id='{reply}' WHERE id='{delivered}';
             INSERT INTO run_final_replies(run_id,message_id,text) VALUES
                 ('{asked_run}','m1','I asked Worker.'),('{finished_run}','m2','Nine'),('{delivered_run}','m3','Ten'),('{stale_run}','m5','Asked Lead.');
             INSERT INTO pending_messages(id,seat_id,task_id,from_seat,text,created_at) VALUES
                 ('{reply}','{worker}','{queued}','{lead}','Count','now'),
                 ('m4','{worker}','{passed_on}','{lead}','Count','now');
             INSERT INTO wake_intents(id,project_id,task_id,target_seat,state,delivered_run_id,continuation_context)
                 VALUES('w1','{project}','{finished}','{worker}','delivered','{finished_run}','context');
             INSERT INTO wake_intents(id,project_id,task_id,target_seat,state)
                 VALUES('w2','{project}','{one_way}','{worker}','pending');
             UPDATE tasks SET input_json='{routine_input}' WHERE id='{one_way}';"
        ))
        .unwrap();
    connection
        .pragma_update(None, "application_id", HULL_APPLICATION_ID)
        .unwrap();
    connection
        .pragma_update(None, "user_version", BASELINE_SCHEMA_VERSION + step as i64)
        .unwrap();
    drop(connection);

    let store = Store::open(&path).unwrap();
    let mut owed: Vec<_> = store
        .owed_replies()
        .unwrap()
        .into_iter()
        .map(|owed| {
            (
                owed.request,
                owed.reply.split(':').next().unwrap().to_owned(),
            )
        })
        .collect();
    owed.sort();
    let mut expected = vec![
        (finished, "Nine".to_owned()),
        (broke, "The work failed before it finished".to_owned()),
    ];
    expected.sort();
    assert_eq!(owed, expected);
    drop(store);
    let connection = Connection::open(&path).unwrap();
    for (task, status, parent) in [
        (queued, Some("waiting"), None),
        (asked, Some("waiting"), None),
        (passed_on, Some("waiting"), Some(asked)),
        (finished, Some("answered"), None),
        (delivered, Some("answered"), None),
        (broke, Some("failed"), None),
        (one_way, None, None),
        (stale, Some("stopped"), None),
        (orphan, Some("stopped"), Some(stale)),
    ] {
        let row: (Option<String>, Option<String>, bool) = connection
            .query_row(
                "SELECT status,parent,delivery_requested FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            (
                status.map(str::to_owned),
                parent.map(|task| task.to_string()),
                true
            ),
            "{task}"
        );
    }
    let queued: i64 = connection
        .query_row("SELECT COUNT(*) FROM pending_messages", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(queued, 3);
    let queued_run = connection
        .query_row(
            "SELECT message_json FROM pending_messages WHERE task_id=?1 AND context IS NOT NULL",
            [one_way.to_string()],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    assert!(queued_run.contains("Count the beds"), "{queued_run}");
}

#[test]
fn queue_migration_keeps_waiting_results_and_answers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hull.sqlite3");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    let step = MIGRATIONS
        .iter()
        .position(|step| step.contains("ADD COLUMN continues_run TEXT"))
        .unwrap();
    migrate(
        &mut connection,
        &MIGRATIONS[..step],
        BASELINE_SCHEMA_VERSION,
    )
    .unwrap();
    let project = hull_core::ProjectId::new();
    let worker = SeatId::new();
    let task = hull_core::TaskId::new();
    let [done, stopped, answered] = [(); 3].map(|()| hull_core::RunId::new());
    let [running, result, read, waiting, chat, delivered] =
        [(); 6].map(|()| hull_core::MessageId::new());
    let results =
        |command: &str| format!(r#"{{"results":[{{"result":{{"task_id":"{command}"}}}}]}}"#);
    connection
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,root) VALUES('{project}','Project','now','/project');
             INSERT INTO seats(id,project_id,name,role,created_at) VALUES('{worker}','{project}','Worker','worker','now');
             INSERT INTO tasks(id,project_id,title,owner,state,outcome,input_json)
                 VALUES('{task}','{project}','Work','{worker}','pending','Count','[]');"
        ))
        .unwrap();
    for (run, state) in [
        (done, "completed"),
        (stopped, "interrupted"),
        (answered, "completed"),
    ] {
        connection
            .execute(
                "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at)
                 VALUES(?1,?2,?3,?4,?5,'route','model','now')",
                rusqlite::params![
                    run.to_string(),
                    project.to_string(),
                    task.to_string(),
                    worker.to_string(),
                    state
                ],
            )
            .unwrap();
    }
    connection
        .execute(
            "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json)
             VALUES(?1,1,1,?2,'now','{}')",
            [done.to_string(), read.to_string()],
        )
        .unwrap();
    for decision in ["waiting", "chat", "delivered"] {
        connection
            .execute(
                "INSERT INTO decisions(project_id,decision_id,requester_seat_id,urgency,created_at,state,revision,
                     blocked_json,question_kind,question,response_options_json,evidence_json,
                     review_links_json,ambiguous_triage_json)
                 VALUES(?1,?2,?3,'normal','now','answered',2,'{}','choose','Which?','[]','[]','[]','[]')",
                [project.to_string(), decision.to_owned(), worker.to_string()],
            )
            .unwrap();
    }
    let wake = |id: hull_core::MessageId,
                task: Option<hull_core::TaskId>,
                source: hull_core::RunId,
                decision: Option<&str>,
                command: Option<&str>,
                context: Option<String>,
                delivered: Option<hull_core::RunId>| {
        connection
            .execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,decision_id,source_run_id,
                     delivered_run_id,state,continuation_context,shell_task_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,CASE WHEN ?7 IS NULL THEN 'pending' ELSE 'delivered' END,?8,?9)",
                rusqlite::params![
                    id.to_string(),
                    task.map(|_| project.to_string()),
                    task.map(|task| task.to_string()),
                    worker.to_string(),
                    decision,
                    source.to_string(),
                    delivered.map(|run| run.to_string()),
                    context,
                    command
                ],
            )
            .unwrap();
    };
    let task_of = Some(task);
    wake(running, task_of, done, None, Some("running"), None, None);
    wake(
        result,
        task_of,
        done,
        None,
        Some("result"),
        Some(results("result")),
        None,
    );
    wake(
        read,
        task_of,
        done,
        None,
        Some("read"),
        Some(results("read")),
        None,
    );
    wake(
        waiting,
        task_of,
        done,
        Some("waiting"),
        None,
        Some("{}".into()),
        None,
    );
    wake(
        chat,
        None,
        stopped,
        Some("chat"),
        None,
        Some("{}".into()),
        None,
    );
    wake(
        delivered,
        task_of,
        done,
        Some("delivered"),
        None,
        Some("Kept".into()),
        Some(answered),
    );

    // A triage row an earlier Hull superseded, held back only by the list on its decision.
    connection
        .execute_batch(&format!(
            "INSERT INTO pending_messages(id,seat_id,from_seat,text,created_at)
                 VALUES('superseded','{worker}','{worker}','Old triage','now');
             UPDATE decisions SET ambiguous_triage_json='[\"superseded\"]' WHERE decision_id='chat';"
        ))
        .unwrap();

    migrate(
        &mut connection,
        MIGRATIONS,
        BASELINE_SCHEMA_VERSION + step as i64,
    )
    .unwrap();

    let superseded: i64 = connection
        .query_row(
            "SELECT count(*) FROM pending_messages WHERE id='superseded'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(superseded, 0, "a superseded triage row is not delivered");
    let rows = |sql: &str| -> Vec<String> {
        connection
            .prepare(sql)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        rows("SELECT id FROM pending_messages ORDER BY rowid"),
        [result.to_string(), waiting.to_string()]
    );
    assert_eq!(
        rows("SELECT id||' '||running||' '||COALESCE(message_id,'') FROM commands ORDER BY rowid"),
        [
            "running 1 ".to_owned(),
            format!("result 0 {result}"),
            "read 0 ".to_owned()
        ]
    );
    assert_eq!(
        rows("SELECT decision_id FROM decisions WHERE continuation_stop='source_interrupted'"),
        ["chat"]
    );
    assert_eq!(
        rows(
            "SELECT answer_context||' '||continues_run FROM runs WHERE answer_context IS NOT NULL"
        ),
        [format!("Kept {done}")]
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
             VALUES('task','completion',0,'{\"path\":\"report.md\"}')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE tasks SET evidence_json='[{\"artifact\":{\"path\":\"notes.md\"}}]' WHERE id='task'",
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

    let values: (bool, String, String, String) = connection
        .query_row(
            "SELECT delivery_requested,owner,outcome_path_context,done_condition
             FROM tasks WHERE id='task'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        values,
        (true, "owner".into(), "path context".into(), "done".into())
    );
    let evidence: String = connection
        .query_row(
            "SELECT json_extract(evidence_json,'$[0].artifact.path')||','||
                    json_extract(evidence_json,'$[1].artifact.path') FROM tasks WHERE id='task'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        evidence, "notes.md,report.md",
        "neither copy loses a reference"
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
fn a_failing_migration_step_rolls_back_alone_and_keeps_the_last_good_version() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../baseline_schema.sql"))
        .unwrap();
    let steps = ["ALTER TABLE seats ADD COLUMN extra TEXT", "NOT SQL"];
    assert!(migrate(&mut connection, &steps, BASELINE_SCHEMA_VERSION).is_err());
    assert_eq!(version_of(&connection), BASELINE_SCHEMA_VERSION + 1);
    connection.execute_batch("SELECT extra FROM seats").unwrap();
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
    assert_eq!(version_of(&connection), newer);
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
    assert_eq!(version_of(&original), BASELINE_SCHEMA_VERSION);
    let seat_name = |db: &Connection| {
        db.query_row("SELECT name FROM seats", [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(seat_name(&original), "Before upgrade");
    let connection = Connection::open(&path).unwrap();
    assert_eq!(version_of(&connection), CURRENT_SCHEMA_VERSION);
    assert_eq!(seat_name(&connection), "Before upgrade");
    let seats: i64 = connection
        .query_row("SELECT COUNT(*) FROM seats", [], |row| row.get(0))
        .unwrap();
    assert_eq!(seats, 1);
}

#[test]
fn saved_routes_become_accounts_and_every_seat_keeps_what_it_ran() {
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
        .execute_batch(
            r#"INSERT INTO projects(id,name,created_at,root) VALUES('p','Project','now','/p');
            INSERT INTO seats(id,project_id,name,role,created_at,model_route_current_json) VALUES
              ('off','p','off','worker','now','{"route_id":"off-sol"}'),
              ('chosen','p','chosen','worker','now','{"route_id":"off-sol","effort":"","speed":"priority"}'),
              ('base','p','base','worker','now','{"route_id":"openai","effort":"low"}'),
              ('gone','p','gone','worker','now','{"route_id":"deleted"}'),
              ('unset','p','unset','worker','now',NULL);
            INSERT INTO runs(id,project_id,seat_id,state,route_id,model,started_at)
              VALUES('r',NULL,'off','completed','off-sol','sol','now');"#,
        )
        .unwrap();
    connection
        .pragma_update(None, "application_id", HULL_APPLICATION_ID)
        .unwrap();
    connection
        .pragma_update(None, "user_version", BASELINE_SCHEMA_VERSION)
        .unwrap();
    drop(connection);
    let routes = directory.path().join("provider-routes.json");
    let saved = serde_json::json!({
        "default_route": "astra",
        "seat_preference": "speed",
        "routes": [
            {"id":"openai","provider_id":"o","model":"luna","effort":"medium","auth":"openai_siwc"},
            {"id":"off-sol","credential_route":"openai","model":"sol","effort":"high","enabled":false},
            {"id":"astra","credential_route":"openai","model":"astra","effort":"xhigh"},
            {"id":"local","provider_id":"l","model":"llama","enabled":false}
        ]
    });
    std::fs::write(&routes, saved.to_string()).unwrap();

    // A rewrite must not silently discard an entry it cannot map to an account.
    std::fs::write(&routes, r#"{"routes":[null]}"#).unwrap();
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::Persistence(
            PersistenceError::ProviderSettingsInvalid
        ))
    ));
    assert_eq!(
        std::fs::read_to_string(&routes).unwrap(),
        r#"{"routes":[null]}"#
    );
    assert_eq!(
        version_of(&Connection::open(&path).unwrap()),
        BASELINE_SCHEMA_VERSION
    );
    std::fs::write(&routes, saved.to_string()).unwrap();

    drop(Store::open(&path).unwrap());

    let connection = Connection::open(&path).unwrap();
    let seat = |id: &str| {
        connection
            .query_row(
                "SELECT model_route_current_json FROM seats WHERE id=?1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
            .map(|json| serde_json::from_str::<hull_core::SeatModelRoute>(&json).unwrap())
            .map(|route| (route.account, route.model, route.effort, route.speed))
    };
    let kept = |account: &str, model: &str, effort: Option<&str>, speed: Option<&str>| {
        Some((
            account.to_owned(),
            model.to_owned(),
            effort.map(str::to_owned),
            speed.map(str::to_owned),
        ))
    };
    // A route that was turned off still says which model its seat runs, and at what effort.
    assert_eq!(seat("off"), kept("openai", "sol", Some("high"), None));
    assert_eq!(
        seat("chosen"),
        kept("openai", "sol", Some(""), Some("priority"))
    );
    assert_eq!(seat("base"), kept("openai", "luna", Some("low"), None));
    assert_eq!(seat("gone"), kept("deleted", "", None, None));
    assert_eq!(seat("unset"), None);
    let run: String = connection
        .query_row("SELECT route_id FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(run, "openai");

    // Only accounts stay; a seat with no saved model starts on what the default route ran.
    let accounts: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&routes).unwrap()).unwrap();
    assert_eq!(
        accounts,
        serde_json::json!({
            "seat_preference": "speed",
            "routes": [
                {"id":"openai","provider_id":"o","model":"astra","effort":"xhigh","auth":"openai_siwc"},
                {"id":"local","provider_id":"l","model":"llama"}
            ]
        })
    );
    let before = std::fs::read(directory.path().join(format!(
        "provider-routes.json.pre-v{}.bak",
        accounts::VERSION
    )))
    .unwrap();
    assert_eq!(before, saved.to_string().into_bytes());

    // A retry after the database committed but before the routes write finishes the file half.
    std::fs::write(&routes, saved.to_string()).unwrap();
    std::fs::write(
        directory.path().join(format!(
            "provider-routes.json.v{}.pending",
            accounts::VERSION
        )),
        [],
    )
    .unwrap();
    drop(Store::open(&path).unwrap());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&routes).unwrap()).unwrap(),
        accounts
    );
    assert!(
        !directory
            .path()
            .join(format!(
                "provider-routes.json.v{}.pending",
                accounts::VERSION
            ))
            .exists()
    );
}
