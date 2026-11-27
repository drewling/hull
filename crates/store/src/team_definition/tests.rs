use super::*;
use hull_core::SeatModelRoute;

#[test]
fn folder_definitions_update_authored_fields_without_touching_runtime_state() {
    let data = tempfile::tempdir().expect("temporary Store data");
    let project_root = tempfile::tempdir().expect("project folder");
    let store = Store::open(data.path().join("store.sqlite")).expect("open Store");
    let mut definition = team_definition();
    definition.missions[0].slices.push(ProjectTeamSlice {
        id: SliceId::new(),
        name: "Second slice".into(),
    });
    definition.missions.push(ProjectTeamMission {
        id: MissionId::new(),
        name: "Second mission".into(),
        goal: None,
        done_condition: None,
        slices: vec![ProjectTeamSlice {
            id: SliceId::new(),
            name: "Second mission slice".into(),
        }],
    });
    assert_eq!(
        store
            .sync_project_team_definition(project_root.path(), &definition)
            .unwrap(),
        ProjectTeamDefinitionSyncOutcome::Created
    );

    let seat = definition.seats[0].id;
    let pending_message = SeatId::new();
    store
        .with_connection(|connection| {
            connection.execute(
                "UPDATE seats SET todo_items_json='[\"keep this todo\"]' WHERE project_id=?1 AND id=?2",
                params![definition.project.to_string(), seat.to_string()],
            )?;
            connection.execute(
                "INSERT INTO pending_messages(id,seat_id,from_seat,text,created_at) VALUES(?1,?2,?3,?4,'test')",
                params![pending_message.to_string(), seat.to_string(), SeatId::new().to_string(), "keep this message"],
            )?;
            Ok(())
        })
        .unwrap();

    definition.name = "Edited project name".to_owned();
    definition.seats[0].name = "Edited seat name".to_owned();
    definition.seats[0].model = Some(SeatModelRoute::new("route-b").expect("valid model route"));
    definition.missions[0].goal = Some("Edited goal".to_owned());
    definition.missions[0].slices[1].name = "Edited slice name".into();
    assert_eq!(
        store
            .sync_project_team_definition(project_root.path(), &definition)
            .unwrap(),
        ProjectTeamDefinitionSyncOutcome::Updated
    );

    let snapshot = store.project_team_definition(definition.project).unwrap();
    assert_eq!(snapshot.definition, definition);
    let retained_state: (String, String) = store
        .with_connection(|connection| {
            Ok(connection.query_row(
                "SELECT todo_items_json,(SELECT text FROM pending_messages WHERE id=?3)
                 FROM seats WHERE project_id=?1 AND id=?2",
                params![
                    definition.project.to_string(),
                    seat.to_string(),
                    pending_message.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(
        retained_state,
        (
            "[\"keep this todo\"]".to_owned(),
            "keep this message".to_owned()
        )
    );
}

#[test]
fn team_file_import_preserves_existing_seat_identity() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(data.path().join("store.sqlite")).unwrap();
    let mut definition = team_definition();
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    definition.seats[1].icon = Some("hammer".into());
    definition.seats[1].role_prompt = None;
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    let restored = store.project_team_definition(definition.project).unwrap();
    assert_eq!(
        restored.definition.seats[1].icon.as_deref(),
        Some("telescope")
    );
    assert_eq!(
        restored.definition.seats[1].role_prompt.as_deref(),
        Some("Research carefully.")
    );
}

#[test]
fn omitted_team_model_keeps_existing_and_pending_routes_during_a_run() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(data.path().join("store.sqlite")).unwrap();
    let mut definition = team_definition();
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    let seat = definition.seats[1].id;
    let task = hull_core::TaskId::new();
    store
        .create_task(definition.project, task, "active", seat)
        .unwrap();
    store.with_connection(|connection| {
        connection.execute(
            "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_task_id) VALUES(?1,?2,?3,?4,'running','route','model','2026-01-01T00:00:00Z',?3)",
            params![hull_core::RunId::new().to_string(), definition.project.to_string(), task.to_string(), seat.to_string()],
        )?;
        Ok(())
    }).unwrap();
    let before = store
        .request_seat_model_change(
            definition.project,
            seat,
            0,
            SeatModelRoute::new("pending").unwrap(),
        )
        .unwrap();
    definition.seats[1].model = None;
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    assert_eq!(
        store
            .seat_model_selection(definition.project, seat)
            .unwrap(),
        before
    );
}

#[test]
fn team_model_import_preserves_pending_failure_and_only_changes_on_new_selection() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(data.path().join("store.sqlite")).unwrap();
    let mut definition = team_definition();
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    let seat = definition.seats[1].id;
    let task = hull_core::TaskId::new();
    let run = hull_core::RunId::new();
    store
        .create_task(definition.project, task, "active", seat)
        .unwrap();
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project: definition.project,
                task,
            },
            seat,
            route_id: "route-a".into(),
            model: "model".into(),
        })
        .unwrap();

    definition.seats[1].model = Some(SeatModelRoute::new("route-b").unwrap());
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    let pending = store
        .seat_model_selection(definition.project, seat)
        .unwrap();
    assert_eq!(
        pending.current,
        Some(SeatModelRoute::new("route-a").unwrap())
    );
    assert_eq!(pending.pending, definition.seats[1].model);
    assert_eq!(pending.revision, 1);
    assert!(!pending.pending_failed);
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    assert_eq!(
        store
            .seat_model_selection(definition.project, seat)
            .unwrap(),
        pending
    );
    assert!(matches!(
        store.request_seat_model_change(
            definition.project,
            seat,
            0,
            SeatModelRoute::new("stale-edit").unwrap(),
        ),
        Err(StoreError::Command(
            crate::CommandErrorKind::RevisionConflict
        ))
    ));

    store
        .finish_run(run, hull_core::RunState::Completed, seat, None)
        .unwrap();
    let failed = store
        .fail_pending_seat_model_change(definition.project, seat, pending.revision)
        .unwrap()
        .unwrap();
    assert!(failed.pending_failed);
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    assert_eq!(
        store
            .seat_model_selection(definition.project, seat)
            .unwrap(),
        failed
    );

    definition.seats[1].model = Some(SeatModelRoute::new("route-c").unwrap());
    store
        .sync_project_team_definition(root.path(), &definition)
        .unwrap();
    let applied = store
        .seat_model_selection(definition.project, seat)
        .unwrap();
    assert_eq!(applied.current, definition.seats[1].model);
    assert_eq!(applied.pending, None);
    assert!(!applied.pending_failed);
    assert_eq!(applied.revision, failed.revision + 1);
}

#[test]
fn folder_definition_without_lead_preserves_runtime_designation() {
    let data = tempfile::tempdir().expect("temporary Store data");
    let project_root = tempfile::tempdir().expect("project folder");
    let store = Store::open(data.path().join("store.sqlite")).expect("open Store");
    let definition = team_definition();
    store
        .sync_project_team_definition(project_root.path(), &definition)
        .unwrap();

    let mut without_file_lead = definition.clone();
    without_file_lead.project_lead_seat_id = None;
    store
        .sync_project_team_definition(project_root.path(), &without_file_lead)
        .unwrap();

    let designation = store.project_lead_designation(definition.project).unwrap();
    assert_eq!(designation.seat, definition.project_lead_seat_id);
}

#[test]
fn folder_definitions_preserve_omitted_rows_and_reject_roots_owned_by_another_project() {
    let data = tempfile::tempdir().expect("temporary Store data");
    let project_root = tempfile::tempdir().expect("project folder");
    let store = Store::open(data.path().join("store.sqlite")).expect("open Store");
    let definition = team_definition();
    store
        .sync_project_team_definition(project_root.path(), &definition)
        .unwrap();

    let extra_seat = ProjectTeamSeat {
        id: SeatId::new(),
        name: "Retained seat".to_owned(),
        role: "worker".to_owned(),
        icon: None,
        role_prompt: None,
        model: None,
        pod: None,
    };
    let mut expanded = definition.clone();
    expanded.seats.push(extra_seat.clone());
    store
        .sync_project_team_definition(project_root.path(), &expanded)
        .unwrap();
    store
        .sync_project_team_definition(project_root.path(), &definition)
        .unwrap();
    assert!(
        store
            .project_roster(definition.project, 20)
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.id == extra_seat.id)
    );

    let before = store.project_team_definition(definition.project).unwrap();
    let mut moved = definition.clone();
    let slice = moved.missions[0].slices.remove(0);
    let mut other = moved.missions[0].clone();
    other.id = MissionId::new();
    other.name = "Other mission".into();
    other.slices.push(slice);
    moved.missions[0].goal = Some("Must roll back".into());
    moved.missions.push(other);
    assert!(matches!(
        store.sync_project_team_definition(project_root.path(), &moved),
        Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict
        ))
    ));
    assert_eq!(
        store.project_team_definition(definition.project).unwrap(),
        before
    );

    let mut another = definition;
    another.project = ProjectId::new();
    assert!(matches!(
        store.sync_project_team_definition(project_root.path(), &another),
        Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict
        ))
    ));
}

#[test]
fn foreign_pod_id_conflict_rolls_back_team_import_even_when_name_also_exists() {
    let data = tempfile::tempdir().unwrap();
    let first_root = tempfile::tempdir().unwrap();
    let second_root = tempfile::tempdir().unwrap();
    let store = Store::open(data.path().join("store.sqlite")).unwrap();
    let first = team_definition();
    let mut second = team_definition();
    store
        .sync_project_team_definition(first_root.path(), &first)
        .unwrap();
    store
        .sync_project_team_definition(second_root.path(), &second)
        .unwrap();
    let first_before = store.project_team_definition(first.project).unwrap();
    let second_before = store.project_team_definition(second.project).unwrap();

    second.name = "Must roll back".into();
    second.pods[0].id = first.pods[0].id;
    second.seats[1].pod = Some(first.pods[0].id);
    second.pods.insert(
        0,
        ProjectTeamPod {
            id: PodId::new(),
            name: "Must not be imported".into(),
        },
    );
    assert!(matches!(
        store.sync_project_team_definition(second_root.path(), &second),
        Err(StoreError::Project(
            crate::ProjectErrorKind::DefinitionConflict
        ))
    ));
    assert_eq!(
        store.project_team_definition(first.project).unwrap(),
        first_before
    );
    assert_eq!(
        store.project_team_definition(second.project).unwrap(),
        second_before
    );
}

fn team_definition() -> ProjectTeamDefinition {
    let lead = SeatId::new();
    let worker = SeatId::new();
    let pod = PodId::new();
    ProjectTeamDefinition {
        project: ProjectId::new(),
        name: "Portable team".to_owned(),
        project_lead_seat_id: Some(lead),
        seats: vec![
            ProjectTeamSeat {
                id: lead,
                name: "Lead".to_owned(),
                role: "lead".to_owned(),
                icon: None,
                role_prompt: None,
                model: None,
                pod: None,
            },
            ProjectTeamSeat {
                id: worker,
                name: "Worker".to_owned(),
                role: "implementer".to_owned(),
                icon: Some("telescope".into()),
                role_prompt: Some("Research carefully.".into()),
                model: Some(SeatModelRoute::new("route-a").expect("valid model route")),
                pod: Some(pod),
            },
        ],
        pods: vec![ProjectTeamPod {
            id: pod,
            name: "Core".to_owned(),
        }],
        missions: vec![ProjectTeamMission {
            id: MissionId::new(),
            name: "First mission".to_owned(),
            goal: Some("Ship a feature".to_owned()),
            done_condition: Some("Acceptance passes".to_owned()),
            slices: vec![ProjectTeamSlice {
                id: SliceId::new(),
                name: "First slice".to_owned(),
            }],
        }],
    }
}
