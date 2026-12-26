use super::*;
use crate::test_support::open_store;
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

fn source_rows(store: &Store, project: ProjectId) -> Vec<(String, String, String, String)> {
    store.with_connection(|connection| {
        let mut query = connection.prepare(
            "SELECT entity_kind,entity_id,path,content_hash FROM portable_definition_sources WHERE project_id=?1 ORDER BY entity_kind,entity_id",
        )?;
        let rows = query.query_map([project.to_string()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }).unwrap()
}

fn varied_definition(root: PathBuf) -> ImportProjectDefinition {
    let mut input = definition(root);
    let worker = SeatId::new();
    input.seats.push(ImportProjectDefinitionSeat {
        id: worker,
        name: "Another worker".into(),
        role: "worker".into(),
        instructions: source("roles/another.md", b"another"),
    });
    input.pods.push(ImportProjectDefinitionPod {
        id: PodId::new(),
        name: "Another pod".into(),
        members: vec![worker],
    });
    input.missions[0].slices.push(ImportProjectDefinitionSlice {
        id: SliceId::new(),
        name: "Second slice".into(),
        spec: None,
    });
    input.missions.push(ImportProjectDefinitionMission {
        id: MissionId::new(),
        name: "Second mission".into(),
        spec: None,
        slices: vec![ImportProjectDefinitionSlice {
            id: SliceId::new(),
            name: "Other slice".into(),
            spec: None,
        }],
    });
    input
}

fn changed_graphs(input: &ImportProjectDefinition) -> Vec<ImportProjectDefinition> {
    let changed = |change: &dyn Fn(&mut ImportProjectDefinition)| {
        let mut graph = input.clone();
        change(&mut graph);
        graph
    };
    let spec = || Some(source("different.md", b"changed spec"));
    vec![
        changed(&|graph| graph.seats[1].name = "Changed worker".into()),
        changed(&|graph| {
            graph.seats[0].instructions = source("roles/lead.md", b"changed instructions");
        }),
        changed(&|graph| {
            let first = graph.pods[0].members[0];
            graph.pods[0].members[0] = graph.pods[1].members[0];
            graph.pods[1].members[0] = first;
        }),
        changed(&|graph| graph.missions[0].name = "Changed mission".into()),
        changed(&|graph| graph.missions[0].spec = spec()),
        changed(&|graph| graph.missions[0].slices[1].name = "Changed slice".into()),
        changed(&|graph| graph.missions[0].slices[0].spec = spec()),
        changed(&|graph| graph.root = graph.root.join("other-root")),
    ]
}

#[test]
fn reimport_is_order_independent_and_changed_graphs_do_not_overwrite() {
    let (root, store) = open_store();
    let input = varied_definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();
    let before = store.project_roster(input.project, 10).unwrap();
    let sources = source_rows(&store, input.project);
    let mut reordered = input.clone();
    reordered.seats.reverse();
    reordered.pods.reverse();
    reordered.missions.reverse();
    for mission in &mut reordered.missions {
        mission.slices.reverse();
    }
    assert_eq!(
        store.import_project_definition(reordered.clone()).unwrap(),
        ProjectDefinitionImportOutcome::Unchanged
    );
    for changed in changed_graphs(&input) {
        assert!(matches!(
            store.import_project_definition(changed),
            Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict
            ))
        ));
    }
    assert_eq!(store.project_roster(input.project, 10).unwrap(), before);
    assert_eq!(source_rows(&store, input.project), sources);
    drop(store);
    let reopened = Store::open(root.path().join("store.sqlite3")).unwrap();
    assert_eq!(reopened.project_roster(input.project, 10).unwrap(), before);
    assert_eq!(source_rows(&reopened, input.project), sources);
    assert_eq!(
        reopened
            .project_lead_designation(input.project)
            .unwrap()
            .seat,
        Some(input.project_lead_seat_id)
    );
    assert_eq!(
        reopened
            .portable_seat_source(input.project, input.project_lead_seat_id)
            .unwrap(),
        Some(input.seats[0].instructions.clone())
    );
    assert_eq!(
        reopened.import_project_definition(reordered).unwrap(),
        ProjectDefinitionImportOutcome::Unchanged
    );
    // An independent local edit also makes the definition conflict.
    reopened
        .rename_project(input.project, "Local project edit")
        .unwrap();
    assert!(matches!(
        reopened.import_project_definition(input),
        Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict
        ))
    ));
}

#[test]
fn reimport_rejects_an_unexpected_existing_seat_without_deleting_it() {
    let (root, store) = open_store();
    let input = varied_definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();
    let extra = SeatId::new();
    store
        .create_seat(input.project, extra, "Local seat", "worker")
        .unwrap();
    assert!(matches!(
        store.import_project_definition(input.clone()),
        Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict
        ))
    ));
    drop(store);
    let reopened = Store::open(root.path().join("store.sqlite3")).unwrap();
    assert!(
        reopened
            .project_roster(input.project, 10)
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.id == extra && seat.name == "Local seat")
    );
}

#[test]
fn portable_seat_source_only_returns_the_requested_projects_seat() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();
    for seat in &input.seats {
        assert_eq!(
            store.portable_seat_source(input.project, seat.id).unwrap(),
            Some(seat.instructions.clone())
        );
    }
    assert_eq!(
        store
            .portable_seat_source(ProjectId::new(), input.seats[0].id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .portable_seat_source(input.project, SeatId::new())
            .unwrap(),
        None
    );
}

#[test]
fn malformed_requested_seat_source_is_not_silently_ignored() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();
    store.with_connection(|connection| {
        connection.execute(
            "UPDATE portable_definition_sources SET content_hash='damaged' WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            params![input.project.to_string(), input.seats[0].id.to_string()],
        )?;
        Ok(())
    }).unwrap();
    let error = store
        .portable_seat_source(input.project, input.seats[0].id)
        .unwrap_err();
    assert!(error.is_kind(&StoreError::Persistence(
        crate::PersistenceError::MalformedRecord
    )));
}

#[test]
fn malformed_definition_is_rejected_before_existing_project_conflict() {
    let (root, store) = open_store();
    let input = definition(root.path().join("workspace"));
    store.import_project_definition(input.clone()).unwrap();

    for role in [
        String::new(),
        "  ".into(),
        "role\n".into(),
        "🧭".repeat(129),
    ] {
        let mut invalid = input.clone();
        invalid.seats[0].role = role;
        invalid.root = root.path().join("different-root");
        assert!(matches!(
            store.import_project_definition(invalid),
            Err(StoreError::Project(
                crate::ProjectErrorKind::InvalidDefinition
            ))
        ));
    }
    let mut duplicate_seat = input.clone();
    duplicate_seat.seats.push(duplicate_seat.seats[0].clone());
    let mut duplicate_pod = input.clone();
    duplicate_pod.pods.push(duplicate_pod.pods[0].clone());
    let mut duplicate_mission = input.clone();
    duplicate_mission
        .missions
        .push(duplicate_mission.missions[0].clone());
    let mut duplicate_slice = input.clone();
    let slice = duplicate_slice.missions[0].slices[0].clone();
    duplicate_slice.missions[0].slices.push(slice);
    for mut duplicate in [
        duplicate_seat,
        duplicate_pod,
        duplicate_mission,
        duplicate_slice,
    ] {
        duplicate.root = root.path().join("different-root");
        assert!(matches!(
            store.import_project_definition(duplicate),
            Err(StoreError::Project(
                crate::ProjectErrorKind::InvalidDefinition
            ))
        ));
    }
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
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
    ));
    assert!(matches!(
        store.project_roster(input.project, 10),
        Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
    ));
    assert!(source_rows(&store, input.project).is_empty());
}

#[test]
fn graph_id_collisions_roll_back_the_whole_import() {
    let (root, store) = open_store();
    let original = definition(root.path().join("original"));
    store.import_project_definition(original.clone()).unwrap();
    let before = store.project_roster(original.project, 10).unwrap();
    for kind in ["seat", "pod", "mission", "slice"] {
        let mut input = definition(root.path().join(kind));
        match kind {
            "seat" => {
                input.project_lead_seat_id = original.project_lead_seat_id;
                input.seats[0].id = original.project_lead_seat_id;
            }
            "pod" => input.pods[0].id = original.pods[0].id,
            "mission" => input.missions[0].id = original.missions[0].id,
            "slice" => input.missions[0].slices[0].id = original.missions[0].slices[0].id,
            _ => unreachable!(),
        }
        assert!(matches!(
            store.import_project_definition(input.clone()),
            Err(StoreError::Project(
                crate::ProjectErrorKind::DefinitionConflict
            ))
        ));
        assert!(matches!(
            store.project_roster(input.project, 10),
            Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
        ));
        assert!(source_rows(&store, input.project).is_empty());
        assert_eq!(store.project_roster(original.project, 10).unwrap(), before);
    }
}
