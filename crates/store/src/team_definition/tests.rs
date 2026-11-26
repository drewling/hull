use super::*;
use hull_core::SeatModelRoute;

#[test]
fn folder_definitions_update_authored_fields_without_touching_runtime_state() {
    let data = tempfile::tempdir().expect("temporary Store data");
    let project_root = tempfile::tempdir().expect("project folder");
    let store = Store::open(data.path().join("store.sqlite")).expect("open Store");
    let mut definition = team_definition();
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
    definition.seats[0].model =
        SeatModelTarget::Explicit(SeatModelRoute::new("route-b").expect("valid model route"));
    definition.missions[0].goal = Some("Edited goal".to_owned());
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
        model: SeatModelTarget::HostDefault,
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
    moved.missions.push(other);
    assert!(matches!(
        store.sync_project_team_definition(project_root.path(), &moved),
        Err(StoreError::ProjectDefinitionConflict)
    ));
    assert_eq!(
        store.project_team_definition(definition.project).unwrap(),
        before
    );

    let mut another = definition;
    another.project = ProjectId::new();
    assert!(matches!(
        store.sync_project_team_definition(project_root.path(), &another),
        Err(StoreError::ProjectDefinitionConflict)
    ));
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
                model: SeatModelTarget::HostDefault,
                pod: None,
            },
            ProjectTeamSeat {
                id: worker,
                name: "Worker".to_owned(),
                role: "implementer".to_owned(),
                model: SeatModelTarget::Explicit(
                    SeatModelRoute::new("route-a").expect("valid model route"),
                ),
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
