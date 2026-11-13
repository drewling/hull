use super::*;

struct LeadRunAuthority {
    run: RunId,
}

fn lead_run_authority(store: &Store, project: ProjectId, lead: SeatId) -> LeadRunAuthority {
    let task = hull_core::TaskId::new();
    store
        .create_task(CommandId::new(), project, task, "Manage the team", lead)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: lead,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    LeadRunAuthority { run }
}

fn create_lead_project(
    store: &Store,
    root_parent: &std::path::Path,
    project: ProjectId,
    lead: SeatId,
) {
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(CommandId::new(), project, "Lead authority test", &root)
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
}

fn lead_slice_input(
    project: ProjectId,
    mission: hull_core::MissionId,
    name: &str,
) -> CreateSliceInput {
    CreateSliceInput {
        command_id: CommandId::new(),
        parent: Scope::new(project, Some(mission), None).unwrap(),
        slice: hull_core::SliceId::new(),
        name: name.to_owned(),
    }
}

#[test]
fn revoked_lead_cannot_mutate_pod() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let authority = lead_run_authority(&store, project, lead);
    store
        .revoke_project_lead(CommandId::new(), project, lead)
        .unwrap();
    assert!(matches!(
        store.create_pod_for_lead(
            CreatePodInput {
                command_id: CommandId::new(),
                project,
                pod: PodId::new(),
                name: "Late pod".to_owned(),
                actor: Actor::Seat(lead),
            },
            authority.run,
            lead,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    assert_eq!(store.project_roster(project, 10).unwrap().pods, Vec::new());
}

#[test]
fn lead_mission_creation_persists_after_store_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let store_path = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let authority = lead_run_authority(&store, project, lead);
    let mission_input = CreateMissionInput {
        command_id: CommandId::new(),
        project,
        mission: hull_core::MissionId::new(),
        name: "Lead mission".to_owned(),
        goal: None,
        done_condition: None,
    };
    store
        .create_mission_for_lead(mission_input.clone(), authority.run, lead)
        .unwrap();
    let run = authority.run;
    let seat = lead;
    store
        .revoke_project_lead(CommandId::new(), project, lead)
        .unwrap();
    assert!(matches!(
        store.create_mission_for_lead(
            CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission: hull_core::MissionId::new(),
                name: "Late mission".to_owned(),
                goal: None,
                done_condition: None,
            },
            run,
            seat,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    drop(store);
    let store = Store::open(&store_path).unwrap();
    let snapshot = store.project_mission_snapshot(project).unwrap();
    assert_eq!(snapshot.missions.len(), 1);
    assert_eq!(snapshot.missions[0].id, mission_input.mission);
    assert_eq!(snapshot.missions[0].name, mission_input.name);
    let event = store
        .events_after(project, hull_core::EventCursor::ZERO, 20)
        .unwrap()
        .events
        .into_iter()
        .find(|event| matches!(event.event, DomainEvent::MissionCreated { mission, .. } if mission == mission_input.mission))
        .expect("lead mission creation must be recorded");
    assert_eq!(event.actor, Actor::Seat(lead));

    assert_eq!(
        store
            .project_mission_snapshot(project)
            .unwrap()
            .missions
            .len(),
        1
    );
}

#[test]
fn lead_slice_creation_checks_run_owner_and_seat_attribution() {
    let directory = tempfile::tempdir().unwrap();
    let store_path = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let other_root = directory.path().join(format!("project-{other_project}"));
    std::fs::create_dir_all(&other_root).unwrap();
    store
        .create_project(
            CommandId::new(),
            other_project,
            "Other project",
            &other_root,
        )
        .unwrap();
    let mission = hull_core::MissionId::new();
    let other_mission = hull_core::MissionId::new();
    create_test_mission(&store, project, mission, "Lead mission");
    create_test_mission(&store, other_project, other_mission, "Other mission");
    let authority = lead_run_authority(&store, project, lead);
    assert!(matches!(
        store
            .create_slice_for_lead(
                lead_slice_input(project, mission, "Stale run slice"),
                RunId::new(),
                lead,
            )
            .unwrap_err(),
        StoreError::RunNotFound
    ));
    let input = lead_slice_input(project, mission, "Lead slice");
    store
        .create_slice_for_lead(input.clone(), authority.run, lead)
        .unwrap();
    assert!(matches!(
        store.create_slice_for_lead(
            lead_slice_input(other_project, other_mission, "Foreign slice"),
            authority.run,
            lead,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    let event = store
        .events_after(project, hull_core::EventCursor::ZERO, 30)
        .unwrap()
        .events
        .into_iter()
        .find(|event| matches!(event.event, DomainEvent::SliceCreated { slice, .. } if slice == input.slice))
        .expect("lead slice creation must be recorded");
    assert_eq!(event.actor, Actor::Seat(lead));

    let run = authority.run;
    let seat = lead;
    store
        .revoke_project_lead(CommandId::new(), project, lead)
        .unwrap();
    assert!(matches!(
        store.create_slice_for_lead(lead_slice_input(project, mission, "Late slice"), run, seat),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    drop(store);
    let store = Store::open(&store_path).unwrap();
    let snapshot = store.project_mission_snapshot(project).unwrap();
    let mission_record = snapshot
        .missions
        .iter()
        .find(|mission_record| mission_record.id == mission)
        .expect("lead mission must remain after Store reopen");
    assert!(
        mission_record
            .slices
            .iter()
            .any(|slice| { slice.id == input.slice && slice.name == input.name })
    );
}

#[test]
fn lead_slice_creation_rejects_mission_from_another_project() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let other_root = directory.path().join(format!("project-{other_project}"));
    std::fs::create_dir_all(&other_root).unwrap();
    store
        .create_project(
            CommandId::new(),
            other_project,
            "Other project",
            &other_root,
        )
        .unwrap();
    let other_mission = hull_core::MissionId::new();
    store
        .create_mission(hull_core::CreateMissionInput {
            command_id: CommandId::new(),
            project: other_project,
            mission: other_mission,
            name: "Other mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let authority = lead_run_authority(&store, project, lead);
    let before = store
        .events_after(project, hull_core::EventCursor::ZERO, 10)
        .unwrap();

    assert!(matches!(
        store.create_slice_for_lead(
            CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(other_mission), None).unwrap(),
                slice: hull_core::SliceId::new(),
                name: "Foreign mission slice".to_owned(),
            },
            authority.run,
            lead,
        ),
        Err(StoreError::MissionNotFound)
    ));
    assert_eq!(
        store
            .events_after(project, hull_core::EventCursor::ZERO, 10)
            .unwrap(),
        before
    );
}
