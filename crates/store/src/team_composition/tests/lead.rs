use super::*;
use hull_core::Scope;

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
    store.ensure_project_lead(project, lead, None).unwrap();
}

fn lead_slice_input(
    project: ProjectId,
    mission: hull_core::MissionId,
    name: &str,
) -> CreateSliceInput {
    CreateSliceInput {
        parent: Scope::new(project, Some(mission), None).unwrap(),
        slice: hull_core::SliceId::new(),
        name: name.to_owned(),
    }
}

#[test]
fn non_designated_member_can_create_a_pod() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let worker = SeatId::new();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    let authority = lead_run_authority(&store, project, worker);
    store
        .create_pod_for_run_owner(
            CreatePodInput {
                project,
                pod: PodId::new(),
                name: "Late pod".to_owned(),
                actor: Actor::Seat(worker),
            },
            authority.run,
            worker,
        )
        .unwrap();
    assert_eq!(store.project_roster(project, 10).unwrap().pods.len(), 1);
}

#[test]
fn seat_creation_requires_a_live_project_member_run() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let worker = SeatId::new();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    let authority = lead_run_authority(&store, project, worker);
    let new_seat = SeatId::new();
    let input = hull_core::CreateSeatInput {
        command_id: CommandId::new(),
        project,
        seat: new_seat,
        name: "New seat".into(),
        role: "worker".into(),
        actor: Actor::Seat(worker),
        initial_model: None,
    };
    assert!(
        store
            .create_seat_for_run(input.clone(), authority.run, lead)
            .is_err()
    );
    store
        .finish_run(authority.run, hull_core::RunState::Cancelled, worker, None)
        .unwrap();
    assert!(
        store
            .create_seat_for_run(input.clone(), authority.run, worker)
            .is_err()
    );
    assert!(
        !store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.id == new_seat)
    );
    let live = lead_run_authority(&store, project, worker);
    store.create_seat_for_run(input, live.run, worker).unwrap();
    assert!(
        store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.id == new_seat)
    );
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
        project,
        mission: hull_core::MissionId::new(),
        name: "Lead mission".to_owned(),
        goal: None,
        done_condition: None,
    };
    store
        .create_mission_for_run_owner(mission_input.clone(), authority.run, lead)
        .unwrap();
    assert!(matches!(
        store.create_mission_for_run_owner(mission_input.clone(), authority.run, lead),
        Err(StoreError::Sqlite(_))
    ));
    drop(store);
    let store = Store::open(&store_path).unwrap();
    let snapshot = store.project_mission_snapshot(project).unwrap();
    assert_eq!(snapshot.missions.len(), 1);
    assert_eq!(snapshot.missions[0].id, mission_input.mission);
    assert_eq!(snapshot.missions[0].name, mission_input.name);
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
fn slice_creation_checks_run_owner_and_persists() {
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
    let stale = lead_slice_input(project, mission, "Stale run slice");
    assert!(matches!(
        store.create_slice_for_run_owner(stale, RunId::new(), lead),
        Err(StoreError::RunNotFound)
    ));
    let input = lead_slice_input(project, mission, "Lead slice");
    store
        .create_slice_for_run_owner(input.clone(), authority.run, lead)
        .unwrap();
    assert!(matches!(
        store.create_slice_for_run_owner(input.clone(), authority.run, lead),
        Err(StoreError::Sqlite(_))
    ));
    let foreign_slice = lead_slice_input(other_project, other_mission, "Foreign slice");
    store
        .create_slice_for_run_owner(foreign_slice.clone(), authority.run, lead)
        .unwrap();
    let other_snapshot = store.project_mission_snapshot(other_project).unwrap();
    assert!(other_snapshot.missions.iter().any(|record| {
        record.id == other_mission
            && record
                .slices
                .iter()
                .any(|slice| slice.id == foreign_slice.slice)
    }));
    drop(store);
    let store = Store::open(&store_path).unwrap();
    let snapshot = store.project_mission_snapshot(project).unwrap();
    let mission_record = snapshot
        .missions
        .iter()
        .find(|mission_record| mission_record.id == mission)
        .expect("lead mission must remain after Store reopen");
    assert_eq!(mission_record.slices.len(), 1);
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
            project: other_project,
            mission: other_mission,
            name: "Other mission".to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
    let authority = lead_run_authority(&store, project, lead);
    let before = store.project_mission_snapshot(project).unwrap();

    assert!(matches!(
        store.create_slice_for_run_owner(
            CreateSliceInput {
                parent: Scope::new(project, Some(other_mission), None).unwrap(),
                slice: hull_core::SliceId::new(),
                name: "Foreign mission slice".to_owned(),
            },
            authority.run,
            lead,
        ),
        Err(StoreError::MissionNotFound)
    ));
    assert_eq!(store.project_mission_snapshot(project).unwrap(), before);
}
