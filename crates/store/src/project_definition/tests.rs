use super::*;
use hull_core::{CommandId, ContentHash, ProjectRelativePath, SourceRevision};

fn source(path: &str, bytes: &[u8]) -> SourceRevision {
    SourceRevision::new(
        ProjectRelativePath::new(path).expect("valid project-relative source path"),
        ContentHash::sha256(bytes),
    )
}

#[test]
fn imported_seats_keep_initial_model_when_definition_is_reimported() {
    let (root, store) = open_store();
    let mut input = definition(root.path().join("workspace"));
    input.initial_model = Some(hull_core::SeatModelRoute::new("route-a").unwrap());
    store.import_project_definition(input.clone()).unwrap();
    for seat in &input.seats {
        assert_eq!(
            store
                .seat_model_selection(input.project, seat.id)
                .unwrap()
                .current,
            hull_core::SeatModelTarget::Explicit(
                hull_core::SeatModelRoute::new("route-a").unwrap()
            )
        );
    }
    input.initial_model = Some(hull_core::SeatModelRoute::new("route-b").unwrap());
    assert_eq!(
        store.import_project_definition(input.clone()).unwrap(),
        ProjectDefinitionImportOutcome::Unchanged
    );
    for seat in &input.seats {
        assert_eq!(
            store
                .seat_model_selection(input.project, seat.id)
                .unwrap()
                .current,
            hull_core::SeatModelTarget::Explicit(
                hull_core::SeatModelRoute::new("route-a").unwrap()
            )
        );
    }
}

fn definition(root: PathBuf) -> ImportProjectDefinition {
    let lead = SeatId::new();
    let worker = SeatId::new();
    let mission = MissionId::new();
    ImportProjectDefinition {
        project: ProjectId::new(),
        name: "Portable project".to_owned(),
        root,
        project_lead_seat_id: lead,
        initial_model: None,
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
fn portable_import_metadata_survives_store_reopen() {
    let (directory, store) = open_store();
    let database = directory.path().join("store.sqlite");
    let input = definition(directory.path().join("workspace"));
    let created = store
        .import_project_definition(input.clone())
        .expect("import portable project before upgrade");
    assert!(matches!(created, ProjectDefinitionImportOutcome::Created));
    drop(store);

    let reopened = Store::open(&database).expect("reopen current Store database");
    assert_eq!(
        reopened
            .project_lead_designation(input.project)
            .unwrap()
            .seat,
        Some(input.project_lead_seat_id)
    );
    let sources = reopened
        .portable_project_definition_sources(input.project)
        .unwrap();
    assert_eq!(sources.len(), 4);
    assert!(sources.iter().any(|reference| {
        reference.entity == PortableDefinitionEntity::Seat(input.project_lead_seat_id)
            && reference.source.path.as_str() == "roles/lead.md"
    }));
    assert_eq!(
        reopened
            .import_project_definition(input.clone())
            .expect("same definition is unchanged after reopen"),
        ProjectDefinitionImportOutcome::Unchanged
    );
}

#[test]
fn changed_pinned_source_or_local_root_conflicts_without_overwriting() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store
        .import_project_definition(input.clone())
        .expect("initial import");
    let roster_before = store.project_roster(input.project, 10).unwrap();
    let sources_before = store
        .portable_project_definition_sources(input.project)
        .unwrap();

    let mut changed_source = input.clone();
    changed_source.seats[0].instructions = source("roles/lead.md", b"changed instructions");
    assert!(matches!(
        store.import_project_definition(changed_source),
        Err(StoreError::ProjectDefinitionConflict)
    ));

    let mut changed_root = input.clone();
    changed_root.root = root.path().join("other-root");
    assert!(matches!(
        store.import_project_definition(changed_root),
        Err(StoreError::ProjectDefinitionConflict)
    ));
    assert_eq!(
        store.project_roster(input.project, 10).unwrap(),
        roster_before
    );
    assert_eq!(
        store
            .portable_project_definition_sources(input.project)
            .unwrap(),
        sources_before
    );

    store
        .rename_project(input.project, "Local project edit")
        .expect("simulate an independent local graph edit");
    assert!(matches!(
        store.import_project_definition(input.clone()),
        Err(StoreError::ProjectDefinitionConflict)
    ));

    assert!(
        store
            .portable_project_definition_sources(input.project)
            .expect("read original refs")
            .iter()
            .any(
                |reference| reference.entity == PortableDefinitionEntity::Seat(input.seats[0].id)
                    && reference.source == input.seats[0].instructions
            )
    );
}

#[test]
fn malformed_definition_is_rejected_before_existing_project_conflict() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();

    let mut invalid = input.clone();
    invalid.seats[0].role.clear();
    invalid.root = root.path().join("different-root");
    assert!(matches!(
        store.import_project_definition(invalid),
        Err(StoreError::InvalidProjectDefinition)
    ));
    assert_eq!(
        store.import_project_definition(input).unwrap(),
        ProjectDefinitionImportOutcome::Unchanged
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
    assert!(
        store
            .portable_project_definition_sources(input.project)
            .expect("query rolled-back metadata")
            .is_empty()
    );
}

#[test]
fn imported_ids_colliding_with_another_project_are_rejected_atomically() {
    let (root, store) = open_store();
    let existing_project = ProjectId::new();
    let colliding_seat = SeatId::new();
    store
        .create_project(
            CommandId::new(),
            existing_project,
            "Existing",
            std::path::Path::new("/project"),
        )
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
