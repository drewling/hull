use super::{
    CURRENT_SCHEMA_VERSION, StoreError, context_compaction, handoff_context, lifecycle,
    manual_context_compaction, migration, project_definition, project_lead, project_mutation,
    routine, run_attempt_pointer, run_handoff_fence, seat_model, seat_turn, team_composition, todo,
    user_model,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

const CREATE_STAGED_WRITES_V48: &str = "CREATE TABLE staged_writes(
    command_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    root_identity TEXT NOT NULL,
    run_id TEXT NOT NULL REFERENCES runs(id),
    path TEXT NOT NULL,
    expected_hash TEXT,
    new_hash TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','settled')),
    status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
    observed_hash TEXT,
    conflict_reason TEXT CHECK(conflict_reason IN
       ('target_changed','post_install_hash_mismatch','project_root_changed','source_revision_changed')),
    undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
    source_entity_kind TEXT CHECK(source_entity_kind IS NULL OR source_entity_kind='seat'),
    source_entity_id TEXT,
    FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id),
    CHECK((source_entity_kind IS NULL AND source_entity_id IS NULL)
       OR (source_entity_kind='seat' AND source_entity_id IS NOT NULL))
);
CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);";

fn migrate_staged_writes_v48(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let has_table: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='staged_writes')",
        [],
        |row| row.get(0),
    )?;
    let column_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('staged_writes')
          WHERE name IN ('command_id','project_id','root_identity','run_id','path','expected_hash',
                         'new_hash','state','status','observed_hash','conflict_reason',
                         'undo_unavailable_round_id')",
        [],
        |row| row.get(0),
    )?;

    if !has_table || column_count != 12 {
        if has_table {
            let row_count: i64 =
                transaction
                    .query_row("SELECT COUNT(*) FROM staged_writes", [], |row| row.get(0))?;
            if row_count != 0 {
                return Err(StoreError::MalformedRecord);
            }
            transaction.execute_batch("DROP TABLE staged_writes;")?;
        }
        transaction.execute_batch(CREATE_STAGED_WRITES_V48)?;
        return Ok(());
    }

    transaction.execute_batch(
        "ALTER TABLE staged_writes RENAME TO staged_writes_v47;
         CREATE TABLE staged_writes(
             command_id TEXT PRIMARY KEY,
             project_id TEXT NOT NULL REFERENCES projects(id),
             root_identity TEXT NOT NULL,
             run_id TEXT NOT NULL REFERENCES runs(id),
             path TEXT NOT NULL,
             expected_hash TEXT,
             new_hash TEXT NOT NULL,
             state TEXT NOT NULL CHECK(state IN ('pending','settled')),
             status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
             observed_hash TEXT,
             conflict_reason TEXT CHECK(conflict_reason IN
                ('target_changed','post_install_hash_mismatch','project_root_changed','source_revision_changed')),
             undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
             source_entity_kind TEXT CHECK(source_entity_kind IS NULL OR source_entity_kind='seat'),
             source_entity_id TEXT,
             FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id),
             CHECK((source_entity_kind IS NULL AND source_entity_id IS NULL)
                OR (source_entity_kind='seat' AND source_entity_id IS NOT NULL))
         );
         INSERT INTO staged_writes(
             command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,
             status,observed_hash,conflict_reason,undo_unavailable_round_id
         )
         SELECT command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,
                status,observed_hash,conflict_reason,undo_unavailable_round_id
           FROM staged_writes_v47;
         DROP TABLE staged_writes_v47;
         CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);",
    )?;
    Ok(())
}

// Keep schema-version checks and transaction boundaries together in their historical order.
#[allow(clippy::too_many_lines)]
pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let mut version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
    }
    if version == 0 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE tasks(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), title TEXT NOT NULL);
             CREATE TABLE queue_items(id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), owner TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled','handed_off')), predecessor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, successor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, version INTEGER NOT NULL DEFAULT 1);
             CREATE UNIQUE INDEX one_pending_queue_item_per_task ON queue_items(task_id) WHERE state='pending';
             CREATE TABLE events(cursor INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE, project_id TEXT NOT NULL REFERENCES projects(id), payload TEXT NOT NULL);
             CREATE TABLE receipts(command_id TEXT PRIMARY KEY, payload_hash TEXT NOT NULL, receipt_json TEXT NOT NULL);
             CREATE TABLE wake_intents(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), task_id TEXT NOT NULL REFERENCES tasks(id), target_seat TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','delivered')), attempts INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE owner_leases(seat_id TEXT PRIMARY KEY, generation INTEGER NOT NULL CHECK(generation > 0), holder TEXT NOT NULL, expires_at TEXT NOT NULL);
             PRAGMA user_version=1;"
        )?;
        transaction.commit()?;
        version = 1;
    }
    if version == 1 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE runs(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 task_id TEXT NOT NULL REFERENCES tasks(id),
                 context_json TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','uncertain')),
                 owner_seat TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 UNIQUE(project_id,id)
             );
             CREATE INDEX runs_by_project_state ON runs(project_id,state);
             CREATE TABLE attempts(
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','interrupted')),
                 route_json TEXT NOT NULL,
                 owner_seat TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 PRIMARY KEY(run_id,attempt_id)
             );
             CREATE TABLE effects(
                 effect_id TEXT PRIMARY KEY,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL,
                 call_id TEXT NOT NULL,
                 tool_name TEXT NOT NULL,
                 arguments_hash TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('intent','dispatched','settled','unknown')),
                 outcome_json TEXT,
                 dispatch_seat TEXT,
                 dispatch_generation INTEGER,
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             CREATE INDEX effects_by_run_state ON effects(run_id,state);
             CREATE TABLE staged_writes(
                 command_id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 root_identity TEXT NOT NULL,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 path TEXT NOT NULL,
                 expected_hash TEXT,
                 new_hash TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('pending','settled')),
                 status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
                 observed_hash TEXT,
                 conflict_reason TEXT CHECK(conflict_reason IN ('target_changed','post_install_hash_mismatch','project_root_changed')),
                 FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id)
             );
             CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
             CREATE TABLE wake_claims(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 wake_id TEXT NOT NULL REFERENCES wake_intents(id),
                 command_id TEXT NOT NULL,
                 seat_id TEXT NOT NULL,
                 holder TEXT NOT NULL,
                 generation INTEGER NOT NULL CHECK(generation > 0),
                 expires_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,wake_id)
             );
             PRAGMA user_version=2;"
        )?;
        transaction.commit()?;
        version = 2;
    }
    if version == 2 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE usage_records(
                 run_id TEXT NOT NULL,
                 attempt_id TEXT NOT NULL,
                 report_key TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 PRIMARY KEY(run_id,attempt_id,report_key),
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             PRAGMA user_version=3;",
        )?;
        transaction.commit()?;
        version = 3;
    }
    if version == 3 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE usage_records ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0);
             CREATE TABLE transcripts(
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 sequence INTEGER NOT NULL CHECK(sequence >= 0),
                 artifact_json TEXT NOT NULL,
                 PRIMARY KEY(run_id,sequence)
             );
             PRAGMA user_version=4;",
        )?;
        transaction.commit()?;
        version = 4;
    }
    if version == 4 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE generate_admissions(
                 command_id TEXT PRIMARY KEY REFERENCES receipts(command_id),
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL
             );
             PRAGMA user_version=5;",
        )?;
        transaction.commit()?;
        version = 5;
    }
    if version == 5 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN next_attempt_at TEXT;
             ALTER TABLE wake_intents ADD COLUMN last_failure TEXT
                 CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled'));
             CREATE TABLE seat_lifecycle(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('awake','idle_pending','dormant')),
                 last_activity_utc TEXT NOT NULL,
                 source_revision TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 PRIMARY KEY(project_id,seat_id)
             );
             CREATE TABLE human_control_leases(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 generation INTEGER NOT NULL CHECK(generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 expires_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,seat_id)
             );
             PRAGMA user_version=6;",
        )?;
        transaction.commit()?;
        version = 6;
    }
    if version == 6 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0);
             CREATE TABLE human_control_state(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 generation INTEGER CHECK(generation IS NULL OR generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 expires_at TEXT,
                 PRIMARY KEY(project_id,seat_id)
             );
             INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                 SELECT project_id,seat_id,generation,control_revision,expires_at FROM human_control_leases;
             PRAGMA user_version=7;",
        )?;
        transaction.commit()?;
        version = 7;
    }
    if version == 7 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN stop_reason TEXT
                 CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted'));
             PRAGMA user_version=8;",
        )?;
        transaction.commit()?;
        version = 8;
    }
    if version == 8 {
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| -> Result<(), StoreError> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(
                "CREATE TABLE runs_with_interrupted(
                     id TEXT PRIMARY KEY,
                     project_id TEXT NOT NULL REFERENCES projects(id),
                     task_id TEXT NOT NULL REFERENCES tasks(id),
                     context_json TEXT NOT NULL,
                     state TEXT NOT NULL CHECK(state IN ('running','interrupted','completed','failed','cancelled','uncertain')),
                     owner_seat TEXT NOT NULL,
                     owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                     UNIQUE(project_id,id)
                 );
                 INSERT INTO runs_with_interrupted(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                     SELECT id,project_id,task_id,context_json,state,owner_seat,owner_generation FROM runs;
                 DROP TABLE runs;
                 ALTER TABLE runs_with_interrupted RENAME TO runs;
                 CREATE INDEX runs_by_project_state ON runs(project_id,state);
                 PRAGMA user_version=9;",
            )?;
            transaction.commit()?;
            Ok(())
        })();
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migration_result?;
        let has_foreign_key_violations: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get(0),
        )?;
        if has_foreign_key_violations {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        version = 9;
    }
    if version == 9 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE projects ADD COLUMN created_at TEXT;
             CREATE TABLE seats(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 name TEXT NOT NULL,
                 role TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );
             CREATE INDEX seats_by_project_created ON seats(project_id,created_at,id);
             PRAGMA user_version=10;",
        )?;
        transaction.commit()?;
        version = 10;
    }
    if version == 10 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE seat_delivery_controls(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 desired_policy TEXT CHECK(desired_policy IS NULL OR desired_policy IN ('automatic','paused')),
                 control_revision INTEGER NOT NULL DEFAULT 0 CHECK(control_revision >= 0),
                 PRIMARY KEY(project_id,seat_id)
             );
             CREATE TABLE held_deliveries(
                 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                 id TEXT NOT NULL UNIQUE,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 original_generation INTEGER CHECK(original_generation IS NULL OR original_generation > 0),
                 source_command_id TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 disposition TEXT NOT NULL CHECK(disposition IN ('held','retired','submitted')),
                 retired_reason TEXT CHECK(retired_reason IS NULL OR retired_reason IN ('user_discarded','superseded')),
                 retired_actor TEXT,
                 disposition_command_id TEXT,
                 disposition_at TEXT,
                 record_json TEXT NOT NULL,
                 CHECK((disposition='held' AND disposition_command_id IS NULL AND disposition_at IS NULL)
                    OR (disposition!='held' AND disposition_command_id IS NOT NULL AND disposition_at IS NOT NULL))
             );
             CREATE INDEX held_deliveries_by_project_seat_sequence
                 ON held_deliveries(project_id,seat_id,sequence);
             PRAGMA user_version=11;",
        )?;
        transaction.commit()?;
        version = 11;
    }
    if version == 11 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE seat_control_sessions(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 request_id TEXT NOT NULL,
                 expected_generation INTEGER CHECK(expected_generation IS NULL OR expected_generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 holder TEXT NOT NULL,
                 runtime_epoch TEXT NOT NULL,
                 actor_json TEXT NOT NULL,
                 outcome TEXT NOT NULL CHECK(outcome IN ('pending','blocked','acquired','released')),
                 reason TEXT CHECK(reason IS NULL OR reason IN ('delivery_in_flight','execution_in_flight','uncancellable_operation','stale_generation','store_unavailable','unsupported_operation')),
                 lease_hash TEXT,
                 PRIMARY KEY(project_id,seat_id),
                 CHECK((outcome='acquired' AND lease_hash IS NOT NULL) OR (outcome!='acquired' AND lease_hash IS NULL))
             );
             PRAGMA user_version=12;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 12 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE missions(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 name TEXT NOT NULL,
                 UNIQUE(project_id,id)
             );
             CREATE TABLE slices(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 mission_id TEXT NOT NULL,
                 name TEXT NOT NULL,
                 UNIQUE(project_id,mission_id,id),
                 FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id)
             );
             CREATE TABLE work_intents(
                 task_id TEXT PRIMARY KEY REFERENCES tasks(id),
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 mission_id TEXT,
                 slice_id TEXT,
                 outcome TEXT NOT NULL,
                 done_condition TEXT NOT NULL,
                 source_revision_json TEXT,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
                 FOREIGN KEY(project_id,mission_id,slice_id) REFERENCES slices(project_id,mission_id,id)
             );
             CREATE TABLE work_evidence(
                 task_id TEXT NOT NULL REFERENCES work_intents(task_id),
                 item_id TEXT NOT NULL REFERENCES queue_items(id),
                 artifact_json TEXT NOT NULL,
                 actor_json TEXT NOT NULL,
                 attached_at TEXT NOT NULL,
                 PRIMARY KEY(task_id,item_id,artifact_json)
             );
             CREATE TABLE work_acceptances(
                 task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 actor_json TEXT NOT NULL,
                 accepted_at TEXT NOT NULL,
                 evidence_json TEXT NOT NULL
             );
             ALTER TABLE queue_items ADD COLUMN blocked_reason TEXT;
             PRAGMA user_version=13;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 13 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE decision_snapshots(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 decision_id TEXT NOT NULL,
                 cursor INTEGER NOT NULL REFERENCES events(cursor),
                 urgency TEXT NOT NULL CHECK(urgency IN ('urgent','normal')),
                 created_at TEXT NOT NULL,
                 current_holder_json TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('open','answered','cancelled')),
                 snapshot_json TEXT NOT NULL,
                 PRIMARY KEY(decision_id,cursor)
             );
             CREATE INDEX decision_snapshots_by_project_cursor
                 ON decision_snapshots(project_id,cursor,decision_id);
             CREATE INDEX decision_snapshots_by_inbox
                 ON decision_snapshots(project_id,state,urgency,created_at,decision_id,cursor);
             PRAGMA user_version=14;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 14 {
        let prior_event_sequence: Option<i64> = connection
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| -> Result<(), StoreError> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(
                r#"CREATE TABLE events_with_global_scope(
                     cursor INTEGER PRIMARY KEY AUTOINCREMENT,
                     event_id TEXT NOT NULL UNIQUE,
                     project_id TEXT REFERENCES projects(id),
                     payload TEXT NOT NULL,
                     CHECK(
                         COALESCE(
                             (project_id IS NULL
                                 AND json_type(payload,'$.scope')='object'
                                 AND json(json_extract(payload,'$.scope'))='{"kind":"owner_global"}')
                             OR
                             (project_id IS NOT NULL
                                 AND json_type(payload,'$.scope')='object'
                                 AND json_type(payload,'$.scope.kind') IS NULL
                                 AND json_type(payload,'$.scope.project')='text'
                                 AND json_extract(payload,'$.scope.project')=project_id),
                             0
                         )
                     )
                 );
                 INSERT INTO events_with_global_scope(cursor,event_id,project_id,payload)
                     SELECT cursor,event_id,project_id,payload FROM events ORDER BY cursor;
                 DROP TABLE events;
                 ALTER TABLE events_with_global_scope RENAME TO events;"#,
            )?;
            let maximum_cursor: i64 =
                transaction.query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
                    row.get(0)
                })?;
            let event_sequence = prior_event_sequence.unwrap_or_default().max(maximum_cursor);
            transaction.execute("DELETE FROM sqlite_sequence WHERE name='events'", [])?;
            if prior_event_sequence.is_some() || maximum_cursor > 0 {
                transaction.execute(
                    "INSERT INTO sqlite_sequence(name,seq) VALUES('events',?1)",
                    [event_sequence],
                )?;
            }
            transaction.execute_batch("PRAGMA user_version=15;")?;
            transaction.commit()?;
            Ok(())
        })();
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migration_result?;
        let has_foreign_key_violations: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get(0),
        )?;
        if has_foreign_key_violations {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 15 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE INDEX events_by_project_cursor ON events(project_id,cursor); PRAGMA user_version=16;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 16 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE work_evidence ADD COLUMN event_cursor INTEGER REFERENCES events(cursor);
             UPDATE work_evidence
                SET event_cursor=(
                    SELECT MIN(e.cursor) FROM events e
                     WHERE e.project_id=(SELECT t.project_id FROM tasks t WHERE t.id=work_evidence.task_id)
                       AND json_extract(e.payload,'$.event.kind')='work_evidence_attached'
                       AND json_extract(e.payload,'$.event.data.task')=work_evidence.task_id
                       AND json_extract(e.payload,'$.event.data.item')=work_evidence.item_id
                       AND json(json_extract(e.payload,'$.event.data.artifact'))=json(work_evidence.artifact_json)
                );
             PRAGMA user_version=17;",
        )?;
        transaction.commit()?;
    }
    user_model::migrate(connection)?;
    migration::migrate_project_list(connection)?;
    migration::migrate_work_execution_inputs(connection)?;
    routine::migrate(connection)?;
    todo::migrate(connection)?;
    seat_turn::migrate(connection)?;
    project_mutation::migrate(connection)?;
    context_compaction::migrate(connection)?;
    team_composition::migrate(connection)?;
    project_lead::migrate(connection)?;
    manual_context_compaction::migrate(connection)?;
    lifecycle::migrate(connection)?;
    project_definition::migrate(connection)?;
    handoff_context::migrate(connection)?;
    run_handoff_fence::migrate(connection)?;
    run_attempt_pointer::migrate(connection)?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 36 || version == 37 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let has_staged_writes: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master
                            WHERE type='table' AND name='staged_writes')",
            [],
            |row| row.get(0),
        )?;
        if has_staged_writes {
            let has_undo_marker: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('staged_writes')
                                WHERE name='undo_unavailable_round_id')",
                [],
                |row| row.get(0),
            )?;
            if !has_undo_marker {
                transaction.execute_batch(
                    "ALTER TABLE staged_writes ADD COLUMN undo_unavailable_round_id INTEGER
                         REFERENCES project_mutation_rounds(id);",
                )?;
            }
        }
        if version == 36 {
            transaction.execute_batch("PRAGMA user_version=37;")?;
        }
        transaction.commit()?;
    }
    seat_model::migrate(connection)?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 38 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE host_conversation_turns(
                 command_id TEXT PRIMARY KEY,
                 payload_hash TEXT NOT NULL,
                 user_text TEXT NOT NULL,
                 assistant_text TEXT,
                 state TEXT NOT NULL CHECK(state IN ('pending','completed','failed','uncertain')),
                 failure TEXT,
                 created_at TEXT NOT NULL,
                 CHECK((state='completed' AND assistant_text IS NOT NULL AND failure IS NULL)
                    OR (state='failed' AND assistant_text IS NULL AND failure IS NOT NULL)
                    OR (state IN ('pending','uncertain') AND assistant_text IS NULL AND failure IS NULL))
             );
             CREATE TABLE host_conversation_draft(
                 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                 revision INTEGER NOT NULL CHECK(revision>0),
                 text TEXT NOT NULL
             );
             PRAGMA user_version=39;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 39 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(include_str!("manual_compact_caller_schema.sql"))?;
        transaction.execute_batch("PRAGMA user_version=40;")?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 40 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        super::work_outcome::migrate_schema(&transaction)?;
        transaction.execute_batch("PRAGMA user_version=41;")?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 41 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE routine_send_operations(
                 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                 operation_id TEXT NOT NULL UNIQUE,
                 project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 payload_version INTEGER NOT NULL CHECK(payload_version > 0),
                 payload_json TEXT,
                 payload_hash TEXT NOT NULL,
                 bindings_json TEXT NOT NULL,
                 held_delivery_id TEXT UNIQUE,
                 stage TEXT NOT NULL CHECK(stage IN
                    ('intent_recorded','work_created','held','generate_admitted','retired')),
                 work_receipt_json TEXT,
                 held_receipt_json TEXT,
                 generate_receipt_json TEXT,
                 retirement_receipt_json TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 CHECK((stage='intent_recorded' AND payload_json IS NOT NULL
                            AND work_receipt_json IS NULL
                            AND held_receipt_json IS NULL AND generate_receipt_json IS NULL
                            AND retirement_receipt_json IS NULL)
                    OR (stage='work_created' AND payload_json IS NOT NULL
                            AND work_receipt_json IS NOT NULL
                            AND held_receipt_json IS NULL AND generate_receipt_json IS NULL
                            AND retirement_receipt_json IS NULL)
                    OR (stage='held' AND payload_json IS NOT NULL
                            AND held_receipt_json IS NOT NULL
                            AND generate_receipt_json IS NULL AND retirement_receipt_json IS NULL)
                    OR (stage='generate_admitted' AND payload_json IS NULL
                            AND generate_receipt_json IS NOT NULL
                            AND retirement_receipt_json IS NULL)
                    OR (stage='retired' AND payload_json IS NULL
                            AND held_receipt_json IS NOT NULL
                            AND generate_receipt_json IS NULL AND retirement_receipt_json IS NOT NULL))
             );
             CREATE TABLE routine_send_command_reservations(
                 command_id TEXT PRIMARY KEY,
                 operation_id TEXT NOT NULL REFERENCES routine_send_operations(operation_id) ON DELETE CASCADE
             );
             CREATE INDEX routine_send_operations_unresolved
                 ON routine_send_operations(project_id,stage,sequence);
             PRAGMA user_version=42;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 42 {
        // Per-source learning cursors are v43 on the merged main base.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        // Existing attempts have unknown dispatch history and must not be promoted to safe.
        transaction.execute_batch(
            "CREATE TABLE user_behavior_cursors(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 model_id TEXT NOT NULL,
                 source_id TEXT NOT NULL,
                 checkpoint_cursor INTEGER NOT NULL CHECK(checkpoint_cursor>=0),
                 enable_cursor INTEGER NOT NULL CHECK(enable_cursor>=0),
                 checkpoint_revision INTEGER NOT NULL CHECK(checkpoint_revision>=0),
                 control_revision INTEGER NOT NULL CHECK(control_revision>0),
                 PRIMARY KEY(project_id,model_id,source_id),
                 FOREIGN KEY(model_id,source_id)
                     REFERENCES user_model_sources(model_id,source_id),
                 CHECK(checkpoint_cursor>=enable_cursor)
             );
             INSERT INTO user_behavior_cursors(
                 project_id,model_id,source_id,checkpoint_cursor,enable_cursor,
                 checkpoint_revision,control_revision
             )
             SELECT aggregate.project_id,source.model_id,source.source_id,
                    COALESCE((SELECT MAX(event.cursor) FROM events event
                               WHERE event.project_id=aggregate.project_id),0),
                    COALESCE((SELECT MAX(event.cursor) FROM events event
                               WHERE event.project_id=aggregate.project_id),0),
                    0,1
               FROM user_model_sources source
               JOIN user_model_aggregates aggregate ON aggregate.model_id=source.model_id
              WHERE aggregate.project_id IS NOT NULL
                AND json_extract(source.source_json,'$.status')='Active';
             PRAGMA user_version=43;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 43 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        // Existing attempts have unknown dispatch history and must not be promoted to safe.
        transaction.execute_batch(
            "ALTER TABLE attempts ADD COLUMN provider_dispatch_certainty TEXT
                 CHECK(provider_dispatch_certainty IS NULL OR provider_dispatch_certainty IN
                    ('not_dispatched','may_have_dispatched'));
             CREATE TABLE blocked_run_resumes(
                 run_id TEXT PRIMARY KEY REFERENCES runs(id),
                 attempt_id TEXT NOT NULL,
                 transcript_high_water INTEGER CHECK(transcript_high_water IS NULL OR transcript_high_water >= 0),
                 transcript_fingerprint TEXT NOT NULL,
                 block_command_id TEXT NOT NULL UNIQUE REFERENCES receipts(command_id),
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             PRAGMA user_version=44;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 44 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TRIGGER blocked_run_resumes_reject_generic_attempts
                 BEFORE INSERT ON attempts
                 WHEN EXISTS(SELECT 1 FROM blocked_run_resumes WHERE run_id=NEW.run_id)
                 BEGIN
                     SELECT RAISE(ABORT, 'blocked run requires explicit safe admission');
                 END;
             PRAGMA user_version=45;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 45 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS tool_call_no_dispatch(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 run_id TEXT NOT NULL,
                 attempt_id TEXT NOT NULL,
                 call_id TEXT NOT NULL,
                 category_json TEXT NOT NULL,
                 outcome_json TEXT NOT NULL,
                 event_cursor INTEGER NOT NULL UNIQUE REFERENCES events(cursor),
                 PRIMARY KEY(project_id,run_id,attempt_id,call_id),
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             PRAGMA user_version=46;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 46 {
        let runs_table_exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runs')",
            [],
            |row| row.get(0),
        )?;
        let human_control_revision_exists = if runs_table_exists {
            connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name='human_control_revision')",
                [],
                |row| row.get::<_, bool>(0),
            )?
        } else {
            false
        };
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        if runs_table_exists && !human_control_revision_exists {
            transaction.execute_batch(
                "ALTER TABLE runs ADD COLUMN human_control_revision INTEGER NOT NULL DEFAULT 0
                     CHECK(human_control_revision >= 0);",
            )?;
        }
        transaction.pragma_update(None, "user_version", 47)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 47 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        migrate_staged_writes_v48(&transaction)?;
        transaction.pragma_update(None, "user_version", 48)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 48 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE seats ADD COLUMN working_directory_revision INTEGER NOT NULL DEFAULT 0
                 CHECK(working_directory_revision >= 0);
             ALTER TABLE seats ADD COLUMN working_directory_path TEXT;",
        )?;
        transaction.pragma_update(None, "user_version", 49)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 49 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS work_cancellations(
                 task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
                 source_item_id TEXT NOT NULL REFERENCES queue_items(id),
                 source_run_id TEXT NOT NULL REFERENCES runs(id),
                 source_attempt_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 reason TEXT NOT NULL,
                 actor_json TEXT NOT NULL,
                 declared_at TEXT NOT NULL,
                 evidence_json TEXT NOT NULL,
                 FOREIGN KEY(source_run_id,source_attempt_id)
                     REFERENCES attempts(run_id,attempt_id)
             );
             PRAGMA user_version=50;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 50 {
        let manifest_hash_exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('portable_project_definitions') WHERE name='manifest_hash')",
            [],
            |row| row.get(0),
        )?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        if !manifest_hash_exists {
            transaction.execute_batch(
                "ALTER TABLE portable_project_definitions ADD COLUMN manifest_hash TEXT;",
            )?;
        }
        transaction.pragma_update(None, "user_version", 51)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 51 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision)
             SELECT seats.project_id,seats.id,'automatic',0 FROM seats
             WHERE NOT EXISTS(
                 SELECT 1 FROM seat_delivery_controls
                 WHERE seat_delivery_controls.project_id=seats.project_id
                     AND seat_delivery_controls.seat_id=seats.id
             );",
        )?;
        transaction.pragma_update(None, "user_version", 52)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 52 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction
            .execute_batch("ALTER TABLE wake_intents ADD COLUMN continuation_context TEXT;")?;
        transaction.pragma_update(None, "user_version", 53)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 53 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE project_mutation_snapshots ADD COLUMN patch_before_bytes BLOB;
             ALTER TABLE project_mutation_snapshots ADD COLUMN patch_after_exists INTEGER
                 CHECK(patch_after_exists IS NULL OR patch_after_exists IN (0,1));
             ALTER TABLE project_mutation_snapshots ADD COLUMN patch_after_hash TEXT;
             ALTER TABLE project_mutation_snapshots ADD COLUMN patch_new_snapshot INTEGER
                 CHECK(patch_new_snapshot IS NULL OR patch_new_snapshot IN (0,1));
             ALTER TABLE project_mutation_rounds ADD COLUMN patch_member_count INTEGER
                 CHECK(patch_member_count IS NULL OR patch_member_count > 0);
             ALTER TABLE project_mutation_rounds ADD COLUMN patch_state TEXT
                 CHECK(patch_state IS NULL OR patch_state IN ('prepared','committed'));
             CREATE UNIQUE INDEX one_prepared_patch_mutation_round_per_project
                 ON project_mutation_rounds(project_id) WHERE patch_state='prepared';",
        )?;
        transaction.pragma_update(None, "user_version", 54)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 54 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE project_mutation_snapshots ADD COLUMN before_mode INTEGER
                 CHECK(before_mode IS NULL OR (before_mode >= 0 AND before_mode <= 4095));",
        )?;
        transaction.pragma_update(None, "user_version", 55)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 55 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE project_mutation_snapshots ADD COLUMN patch_before_mode INTEGER
                 CHECK(patch_before_mode IS NULL OR (patch_before_mode >= 0 AND patch_before_mode <= 4095));",
        )?;
        transaction.pragma_update(None, "user_version", 56)?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 56 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE project_mutation_snapshots ADD COLUMN patch_after_mode INTEGER
                 CHECK(patch_after_mode IS NULL OR (patch_after_mode >= 0 AND patch_after_mode <= 4095));",
        )?;
        transaction.pragma_update(None, "user_version", 57)?;
        transaction.commit()?;
    }
    Ok(())
}
