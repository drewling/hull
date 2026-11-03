use hull_core::{
    CommandId, ContentHash, FileWriteConflictReason, FileWriteStatus, OwnerFence, ProjectId,
    ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
    TaskId, Timestamp,
};
use hull_store::{
    CURRENT_SCHEMA_VERSION, ImportProjectDefinition, ImportProjectDefinitionSeat,
    PortableDefinitionEntity, PrepareLeadSeatInstructionWrite, ProjectOperationPermit,
    RecoveryStart, Store, StoreError,
};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Fixture {
    _directory: TempDir,
    database: PathBuf,
    root: PathBuf,
    store: Store,
    project: ProjectId,
    lead: SeatId,
    run: RunId,
    fence: OwnerFence,
    operation: ProjectOperationPermit,
    expected: hull_store::PortableSourceReference,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary fixture directory");
    let database = directory.path().join("store.sqlite3");
    let root = directory.path().join("project");
    fs::create_dir_all(root.join("roles")).expect("create project source directory");
    fs::write(root.join("roles/lead.md"), b"old instructions").expect("write initial source");

    let store = Store::open(&database).expect("open Store");
    let project = ProjectId::new();
    let lead = SeatId::new();
    let expected_source = SourceRevision::new(
        ProjectRelativePath::new("roles/lead.md").expect("valid source path"),
        ContentHash::sha256(b"old instructions"),
    );
    store
        .import_project_definition(ImportProjectDefinition {
            command_id: CommandId::new(),
            project,
            name: "Source revision fixture".to_owned(),
            root: root.clone(),
            source_hash: ContentHash::sha256(b"definition"),
            manifest_hash: ContentHash::sha256(b"manifest"),
            project_lead_seat_id: lead,
            seats: vec![ImportProjectDefinitionSeat {
                id: lead,
                name: "Lead".to_owned(),
                role: "lead".to_owned(),
                instructions: expected_source.clone(),
            }],
            pods: Vec::new(),
            missions: Vec::new(),
        })
        .expect("import portable project definition");
    let expected = store
        .portable_project_definition_sources(project)
        .expect("read imported source references")
        .expect("portable source metadata")
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(lead))
        .expect("lead source reference");

    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Revise lead instructions",
            QueueItemId::new(),
            lead,
        )
        .expect("create lead task");
    let operation = store
        .begin_project_operation(project)
        .expect("begin project operation");
    let fence = store
        .acquire_owner(
            lead,
            "source-revision-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .expect("acquire lead owner")
        .fence;
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).expect("project scope"),
                fence,
                vec![expected.source.clone()],
            ),
            &operation.as_ref(),
        )
        .expect("begin lead run");

    Fixture {
        _directory: directory,
        database,
        root,
        store,
        project,
        lead,
        run,
        fence,
        operation,
        expected,
    }
}

fn command(
    fixture: &Fixture,
    command_id: CommandId,
    expected: hull_store::PortableSourceReference,
    bytes: &[u8],
) -> PrepareLeadSeatInstructionWrite {
    PrepareLeadSeatInstructionWrite {
        command_id,
        project: fixture.project,
        run: fixture.run,
        project_root: fixture.root.clone(),
        expected_source: expected,
        bytes: bytes.to_vec(),
        fence: fixture.fence,
        tool_round: None,
    }
}

fn current_reference(fixture: &Fixture) -> hull_store::PortableSourceReference {
    fixture
        .store
        .portable_project_definition_sources(fixture.project)
        .expect("read portable source references")
        .expect("portable source metadata")
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(fixture.lead))
        .expect("lead source reference")
}

fn update_reference(
    database: &Path,
    project: ProjectId,
    lead: SeatId,
    path: &str,
    hash: &ContentHash,
) {
    Connection::open(database)
        .expect("open test database")
        .execute(
            "UPDATE portable_definition_sources SET path=?3,content_hash=?4
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            rusqlite::params![project.to_string(), lead.to_string(), path, hash.as_str()],
        )
        .expect("change source reference for conflict test");
}

#[test]
fn lead_instruction_write_updates_hash_at_the_same_path_and_replays_once() {
    let fixture = fixture();
    let manifest_hash = fixture
        .store
        .portable_project_definition_sources(fixture.project)
        .expect("read portable project definition")
        .expect("portable metadata")
        .manifest_hash
        .expect("manifest digest for new import");
    let command_id = CommandId::new();
    let input = command(
        &fixture,
        command_id,
        fixture.expected.clone(),
        b"new instructions",
    );
    let receipt = fixture
        .store
        .prepare_lead_seat_instruction_write(input.clone(), &fixture.operation.as_ref())
        .expect("prepare lead instruction write");
    assert_eq!(
        fixture
            .store
            .prepare_lead_seat_instruction_write(input, &fixture.operation.as_ref())
            .expect("replay same preparation"),
        receipt
    );

    let installed = fixture
        .store
        .install_staged_write(
            &fixture.root,
            command_id,
            fixture.fence,
            &fixture.operation.as_ref(),
        )
        .expect("install and settle source revision");
    assert_eq!(installed.status, FileWriteStatus::Installed);
    assert_eq!(
        fs::read(fixture.root.join("roles/lead.md")).expect("read updated instructions"),
        b"new instructions"
    );
    let current = current_reference(&fixture);
    assert_eq!(current.source.path, fixture.expected.source.path);
    assert_eq!(
        current.source.content_hash,
        ContentHash::sha256(b"new instructions")
    );
    assert_eq!(current.entity, fixture.expected.entity);
    assert_eq!(
        fixture
            .store
            .portable_project_definition_sources(fixture.project)
            .expect("read portable project definition after update")
            .expect("portable metadata after update")
            .manifest_hash,
        Some(manifest_hash)
    );
    assert_eq!(
        fixture
            .store
            .install_staged_write(
                &fixture.root,
                command_id,
                fixture.fence,
                &fixture.operation.as_ref(),
            )
            .expect("replay settled installation"),
        installed
    );
}

#[test]
fn stale_expected_source_is_rejected_before_a_write_is_journaled() {
    let fixture = fixture();
    let mut stale = fixture.expected.clone();
    stale.source.content_hash = ContentHash::sha256(b"stale version");
    let result = fixture.store.prepare_lead_seat_instruction_write(
        command(&fixture, CommandId::new(), stale, b"new instructions"),
        &fixture.operation.as_ref(),
    );
    assert!(matches!(result, Err(StoreError::SourceRevisionChanged)));
    assert_eq!(
        fs::read(fixture.root.join("roles/lead.md")).expect("read unchanged instructions"),
        b"old instructions"
    );
    assert_eq!(
        fixture
            .store
            .startup_snapshot(fixture.project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
}

#[test]
fn changed_portable_reference_conflicts_without_retargeting_or_overwriting() {
    let fixture = fixture();
    let command_id = CommandId::new();
    fixture
        .store
        .prepare_lead_seat_instruction_write(
            command(
                &fixture,
                command_id,
                fixture.expected.clone(),
                b"new instructions",
            ),
            &fixture.operation.as_ref(),
        )
        .expect("prepare instruction write");
    update_reference(
        &fixture.database,
        fixture.project,
        fixture.lead,
        "roles/elsewhere.md",
        &ContentHash::sha256(b"other revision"),
    );

    let record = fixture
        .store
        .install_staged_write(
            &fixture.root,
            command_id,
            fixture.fence,
            &fixture.operation.as_ref(),
        )
        .expect("settle source reference conflict");
    assert_eq!(record.status, FileWriteStatus::Conflict);
    assert_eq!(
        record.conflict_reason,
        Some(FileWriteConflictReason::SourceRevisionChanged)
    );
    assert_eq!(
        fs::read(fixture.root.join("roles/lead.md")).expect("read preserved file"),
        b"old instructions"
    );
    let current = current_reference(&fixture);
    assert_eq!(current.source.path.as_str(), "roles/elsewhere.md");
    assert_eq!(
        current.source.content_hash,
        ContentHash::sha256(b"other revision")
    );
}

#[test]
fn newer_lead_instruction_contents_survive_a_staged_write_conflict() {
    let fixture = fixture();
    let command_id = CommandId::new();
    fixture
        .store
        .prepare_lead_seat_instruction_write(
            command(
                &fixture,
                command_id,
                fixture.expected.clone(),
                b"stale lead instructions",
            ),
            &fixture.operation.as_ref(),
        )
        .expect("prepare stale instruction write");

    let newer_instructions = b"newer authored instructions";
    fs::write(fixture.root.join("roles/lead.md"), newer_instructions)
        .expect("author newer lead instructions after staging");

    let record = fixture
        .store
        .install_staged_write(
            &fixture.root,
            command_id,
            fixture.fence,
            &fixture.operation.as_ref(),
        )
        .expect("settle stale instruction conflict");
    assert_eq!(record.status, FileWriteStatus::Conflict);
    assert_eq!(
        record.conflict_reason,
        Some(FileWriteConflictReason::TargetChanged)
    );
    assert_eq!(
        record.observed_hash,
        Some(ContentHash::sha256(newer_instructions))
    );
    assert_eq!(
        fs::read(fixture.root.join("roles/lead.md")).expect("read preserved instructions"),
        newer_instructions
    );
    assert_eq!(current_reference(&fixture).source, fixture.expected.source);
}

#[test]
fn v47_staged_write_data_survives_forward_schema_migration() {
    let fixture = fixture();
    let command_id = CommandId::new();
    fixture
        .store
        .prepare_lead_seat_instruction_write(
            command(
                &fixture,
                command_id,
                fixture.expected.clone(),
                b"new instructions",
            ),
            &fixture.operation.as_ref(),
        )
        .expect("prepare pending staged write");

    let database = fixture.database.clone();
    let project = fixture.project;
    let run = fixture.run;
    let root_identity = fixture.root.to_string_lossy().into_owned();
    let expected_hash = fixture.expected.source.content_hash.clone();
    let new_hash = ContentHash::sha256(b"new instructions");
    drop(fixture.operation);
    drop(fixture.store);

    Connection::open(&database)
        .expect("open legacy database")
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
             BEGIN IMMEDIATE;
             ALTER TABLE staged_writes RENAME TO staged_writes_v48;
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
                    ('target_changed','post_install_hash_mismatch','project_root_changed')),
                 undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
                 FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id)
             );
             INSERT INTO staged_writes(
                 command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,
                 status,observed_hash,conflict_reason,undo_unavailable_round_id
             )
             SELECT command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state,
                    status,observed_hash,conflict_reason,undo_unavailable_round_id
               FROM staged_writes_v48;
             DROP TABLE staged_writes_v48;
             CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
             ALTER TABLE seats DROP COLUMN working_directory_path;
             ALTER TABLE seats DROP COLUMN working_directory_revision;
             ALTER TABLE wake_intents DROP COLUMN continuation_context;
             PRAGMA user_version=47;
             COMMIT;",
        )
        .expect("construct v47 database with a pending write");

    let migrated = Store::open(&database).expect("migrate existing v47 Store database");
    let snapshot = migrated
        .startup_snapshot(project, 100)
        .expect("read pending staged write after migration");
    assert_eq!(snapshot.staged_writes.len(), 1);
    let pending = &snapshot.staged_writes[0];
    assert_eq!(pending.command_id, command_id);
    assert_eq!(pending.project, project);
    assert_eq!(pending.run, run);
    let pending_root = Path::new(&pending.root_identity)
        .canonicalize()
        .expect("canonicalize migrated project root");
    let expected_root = Path::new(&root_identity)
        .canonicalize()
        .expect("canonicalize expected project root");
    assert_eq!(pending_root, expected_root);
    assert_eq!(pending.path.as_str(), "roles/lead.md");
    assert_eq!(pending.expected_hash.as_ref(), Some(&expected_hash));
    assert_eq!(pending.new_hash, new_hash);

    let connection = Connection::open(&database).expect("inspect migrated database");
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read schema version");
    let (source_kind, source_id): (Option<String>, Option<String>) = connection
        .query_row(
            "SELECT source_entity_kind,source_entity_id FROM staged_writes WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read newly migrated source fields");
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!((source_kind, source_id), (None, None));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One crash-recovery scenario validates rename, transactional rollback, takeover, and CAS replay."
)]
fn renamed_instruction_recovers_after_settlement_crash_and_owner_takeover() {
    let fixture = fixture();
    let command_id = CommandId::new();
    fixture
        .store
        .prepare_lead_seat_instruction_write(
            command(
                &fixture,
                command_id,
                fixture.expected.clone(),
                b"new instructions",
            ),
            &fixture.operation.as_ref(),
        )
        .expect("prepare instruction write");
    Connection::open(&fixture.database)
        .expect("open test database")
        .execute_batch(
            "CREATE TRIGGER reject_source_settlement BEFORE UPDATE ON staged_writes
             WHEN NEW.state='settled'
             BEGIN SELECT RAISE(ABORT,'injected settlement crash'); END;",
        )
        .expect("install settlement failure trigger");
    assert!(matches!(
        fixture.store.install_staged_write(
            &fixture.root,
            command_id,
            fixture.fence,
            &fixture.operation.as_ref(),
        ),
        Err(StoreError::Sqlite(_))
    ));
    assert_eq!(
        fs::read(fixture.root.join("roles/lead.md")).expect("read renamed instructions"),
        b"new instructions"
    );
    assert_eq!(current_reference(&fixture).source, fixture.expected.source);
    assert_eq!(
        fixture
            .store
            .startup_snapshot(fixture.project, 100)
            .unwrap()
            .staged_writes
            .len(),
        1
    );
    Connection::open(&fixture.database)
        .expect("open test database")
        .execute_batch("DROP TRIGGER reject_source_settlement;")
        .expect("remove failure trigger");

    let project = fixture.project;
    let run = fixture.run;
    let old_fence = fixture.fence;
    let root = fixture.root.clone();
    let database = fixture.database.clone();
    let lead = fixture.lead;
    drop(fixture.operation);
    drop(fixture.store);

    let store = Store::open(&database).expect("reopen Store after crash");
    let RecoveryStart::Lease(recovery) = store
        .begin_project_recovery(project)
        .expect("start project recovery")
    else {
        panic!("pending source write requires recovery");
    };
    let recovery_ref = recovery.as_ref();
    store
        .release_owner_during_recovery(project, old_fence, "source-revision-test", &recovery_ref)
        .expect("release stale owner during recovery");
    let replacement_fence = store
        .acquire_owner_during_recovery(
            project,
            lead,
            "source-revision-takeover",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &recovery_ref,
        )
        .expect("acquire replacement owner")
        .fence;
    store
        .transition_run_during_recovery(
            CommandId::new(),
            project,
            run,
            RunState::Interrupted,
            replacement_fence,
            &recovery_ref,
        )
        .expect("mark crashed run interrupted during recovery");
    let records = store
        .reconcile_staged_writes_for_project(&root, project, 10, &recovery_ref)
        .expect("reconcile renamed staged instruction");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].command_id, command_id);
    assert_eq!(records[0].status, FileWriteStatus::Installed);
    let current = store
        .portable_project_definition_sources(project)
        .expect("read recovered source reference")
        .expect("portable source metadata")
        .references
        .into_iter()
        .find(|reference| reference.entity == PortableDefinitionEntity::Seat(lead))
        .expect("lead source reference");
    assert_eq!(current.source.path.as_str(), "roles/lead.md");
    assert_eq!(
        current.source.content_hash,
        ContentHash::sha256(b"new instructions")
    );
    assert_eq!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    recovery.finish(&store).expect("finish source recovery");
}
