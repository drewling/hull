use super::*;
use hull_core::{ContentHash, ProjectRelativePath, SourceRevision};

fn source(path: &str, bytes: &[u8]) -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new(path).expect("valid project-relative source path"),
        ContentHash::sha256(bytes),
    )
}

fn definition(root: PathBuf) -> ImportProjectDefinition {
    let lead = SeatId::new();
    let worker = SeatId::new();
    let mission = MissionId::new();
    ImportProjectDefinition {
        command_id: CommandId::new(),
        project: ProjectId::new(),
        name: "Portable project".to_owned(),
        root,
        source_hash: ContentHash::sha256(b"manifest and referenced file bytes"),
        manifest_hash: ContentHash::sha256(b"manifest bytes"),
        project_lead_seat_id: lead,
        seats: vec![
            ImportProjectDefinitionSeat {
                id: lead,
                name: "Lead".to_owned(),
                role: "lead".to_owned(),
                instructions: source("roles/lead.md", b"lead instructions"),
            },
            ImportProjectDefinitionSeat {
                id: worker,
                name: "Worker".to_owned(),
                role: "implementer".to_owned(),
                instructions: source("roles/worker.md", b"worker instructions"),
            },
        ],
        pods: vec![ImportProjectDefinitionPod {
            id: PodId::new(),
            name: "Core".to_owned(),
            members: vec![worker],
        }],
        missions: vec![ImportProjectDefinitionMission {
            id: mission,
            name: "First mission".to_owned(),
            spec: Some(source("missions/first/SPEC.md", b"mission spec")),
            slices: vec![ImportProjectDefinitionSlice {
                id: SliceId::new(),
                name: "First slice".to_owned(),
                spec: Some(source("missions/first/slices/01/SPEC.md", b"slice spec")),
            }],
        }],
    }
}

fn open_store() -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().expect("temporary Store directory");
    let store = Store::open(directory.path().join("store.sqlite")).expect("open Store");
    (directory, store)
}

#[test]
fn portable_definition_import_is_atomic_and_exact_reopen_is_a_noop() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    let created = store
        .import_project_definition(input.clone())
        .expect("import full graph");
    let ProjectDefinitionImportOutcome::Created(receipt) = created else {
        panic!("first import must create the project graph");
    };
    assert!(receipt.first_cursor.is_some());
    assert_eq!(
        store
            .project_lead_designation(input.project)
            .expect("read imported project lead")
            .seat,
        Some(input.project_lead_seat_id)
    );

    let replay = store
        .import_project_definition(input.clone())
        .expect("replay same command");
    assert_eq!(replay, ProjectDefinitionImportOutcome::Created(receipt));

    let mut unchanged = input.clone();
    unchanged.command_id = CommandId::new();
    assert_eq!(
        store
            .import_project_definition(unchanged)
            .expect("same source and graph should reopen without writes"),
        ProjectDefinitionImportOutcome::Unchanged
    );

    let sources = store
        .portable_project_definition_sources(input.project)
        .expect("read portable source references")
        .expect("project is marked portable");
    assert_eq!(sources.source_hash, input.source_hash);
    assert_eq!(sources.references.len(), 4);
    assert!(sources.references.iter().any(|reference| {
        reference.entity == PortableDefinitionEntity::Seat(input.project_lead_seat_id)
            && reference.source.path.as_str() == "roles/lead.md"
    }));
}

#[test]
fn portable_import_receipt_replays_after_store_reopen() {
    let (directory, store) = open_store();
    let database = directory.path().join("store.sqlite");
    let input = definition(directory.path().join("workspace"));
    let created = store
        .import_project_definition(input.clone())
        .expect("import portable project before upgrade");
    assert!(matches!(
        created,
        ProjectDefinitionImportOutcome::Created(_)
    ));
    drop(store);

    let reopened = Store::open(&database).expect("reopen current Store database");
    assert_eq!(
        reopened
            .import_project_definition(input.clone())
            .expect("replay original import after reopen"),
        created
    );
    assert_eq!(
        reopened
            .portable_project_definition_sources(input.project)
            .expect("read portable metadata after reopen")
            .expect("portable metadata remains")
            .manifest_hash,
        Some(input.manifest_hash)
    );
}

#[test]
fn changed_definition_digest_or_local_root_conflicts_without_overwriting() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store
        .import_project_definition(input.clone())
        .expect("initial import");

    let mut changed_digest = input.clone();
    changed_digest.command_id = CommandId::new();
    changed_digest.source_hash = ContentHash::sha256(b"changed authored bytes");
    assert!(matches!(
        store.import_project_definition(changed_digest),
        Err(StoreError::ProjectDefinitionConflict)
    ));

    let mut changed_root = input.clone();
    changed_root.command_id = CommandId::new();
    changed_root.root = root.path().join("other-root");
    assert!(matches!(
        store.import_project_definition(changed_root),
        Err(StoreError::ProjectDefinitionConflict)
    ));

    store
        .rename_project(CommandId::new(), input.project, "Local project edit")
        .expect("simulate an independent local graph edit");
    let mut stale_graph = input.clone();
    stale_graph.command_id = CommandId::new();
    assert!(matches!(
        store.import_project_definition(stale_graph),
        Err(StoreError::ProjectDefinitionConflict)
    ));

    assert_eq!(
        store
            .portable_project_definition_sources(input.project)
            .expect("read original refs")
            .expect("original definition remains")
            .source_hash,
        input.source_hash
    );
}

#[test]
fn failed_source_write_rolls_back_the_entire_imported_graph() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_portable_source BEFORE INSERT ON portable_definition_sources
                 BEGIN SELECT RAISE(ABORT,'injected import failure'); END;",
            )?;
            Ok(())
        })
        .expect("install test-only failure trigger");

    assert!(matches!(
        store.import_project_definition(input.clone()),
        Err(StoreError::Sqlite(_))
    ));
    assert!(matches!(
        store.project_roster(input.project, 10),
        Err(StoreError::ProjectNotFound)
    ));
    assert_eq!(
        store
            .portable_project_definition_sources(input.project)
            .expect("query rolled-back metadata"),
        None
    );
}

#[test]
fn invalid_membership_is_rejected_before_any_graph_write() {
    let (root, store) = open_store();
    let mut input = definition(root.path().join("workspace"));
    input.pods.push(ImportProjectDefinitionPod {
        id: PodId::new(),
        name: "Second pod".to_owned(),
        members: vec![input.seats[1].id],
    });
    assert!(matches!(
        store.import_project_definition(input.clone()),
        Err(StoreError::InvalidProjectDefinition)
    ));
    assert!(matches!(
        store.project_roster(input.project, 10),
        Err(StoreError::ProjectNotFound)
    ));
}

#[test]
fn imported_ids_colliding_with_another_project_are_rejected_atomically() {
    let (root, store) = open_store();
    let existing_project = ProjectId::new();
    let colliding_seat = SeatId::new();
    store
        .create_project(CommandId::new(), existing_project, "Existing")
        .expect("create unrelated project");
    store
        .create_seat(
            CommandId::new(),
            existing_project,
            colliding_seat,
            "Existing seat",
            "worker",
        )
        .expect("create unrelated seat");

    let mut input = definition(root.path().join("workspace"));
    input.project_lead_seat_id = colliding_seat;
    input.seats[0].id = colliding_seat;
    assert!(matches!(
        store.import_project_definition(input.clone()),
        Err(StoreError::ProjectDefinitionConflict)
    ));
    assert!(matches!(
        store.project_roster(input.project, 10),
        Err(StoreError::ProjectNotFound)
    ));
}
