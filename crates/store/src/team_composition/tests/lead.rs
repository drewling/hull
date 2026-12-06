use super::*;
use hull_core::Scope;

struct LeadRunAuthority {
    run: RunId,
}

fn first_work(
    project: ProjectId,
    seat: SeatId,
    run: RunId,
    owner: SeatId,
) -> hull_core::CreateProjectLeadWorkInput {
    let task = hull_core::TaskId::new();
    hull_core::CreateProjectLeadWorkInput {
        work: hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Initial instructions".into(),
            outcome: "Ready".into(),
            done_condition: "Instructions read".into(),
            owner: seat,
        },
        execution_input: hull_core::ArtifactRef {
            path: hull_core::ProjectRelativePath::new(format!("{project}/work/{task}/input.json"))
                .unwrap(),
            content_hash: hull_core::ContentHash::sha256(b"instructions"),
            media_type: Some("application/json".into()),
        },
        run,
        owner,
        wake: hull_core::WakeId::new(),
    }
}

fn lead_run_authority(store: &Store, project: ProjectId, lead: SeatId) -> LeadRunAuthority {
    let task = hull_core::TaskId::new();
    store
        .create_task(project, task, "Manage the team", lead)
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
        .create_project(project, "Lead authority test", &root)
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

struct ArchivedTarget {
    _directory: tempfile::TempDir,
    store: Store,
    target: ProjectId,
    owner: SeatId,
    worker: SeatId,
    run: RunId,
    mission: hull_core::MissionId,
    pod: PodId,
}

fn archived_target() -> ArchivedTarget {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("archived.sqlite3")).unwrap();
    let source = ProjectId::new();
    let owner = SeatId::new();
    create_lead_project(&store, directory.path(), source, owner);
    let (target, worker) =
        create_project_with_seat(&store, directory.path(), "Target", "Worker", "worker");
    let mission = hull_core::MissionId::new();
    create_test_mission(&store, target, mission, "Existing");
    let pod = create_test_pod(&store, target, worker, "Existing pod");
    let run = lead_run_authority(&store, source, owner).run;
    store.set_project_archived(target, true).unwrap();
    ArchivedTarget {
        _directory: directory,
        store,
        target,
        owner,
        worker,
        run,
        mission,
        pod,
    }
}

#[test]
fn live_run_cannot_mutate_an_archived_target() {
    let f = archived_target();
    let pod = PodId::new();
    let first_seat = SeatId::new();
    let delegated_seat = SeatId::new();
    let mission = hull_core::MissionId::new();
    let slice = hull_core::SliceId::new();
    let first_input = first_work(f.target, first_seat, f.run, f.owner);
    let delegated_input = first_work(f.target, delegated_seat, f.run, f.owner);
    let create_seat = |seat| hull_core::CreateSeatInput {
        project: f.target,
        seat,
        name: "New worker".into(),
        role: "worker".into(),
        icon: None,
        role_prompt: None,
        actor: Actor::Seat(f.owner),
        initial_model: None,
    };
    let operations = [
        (
            "create pod",
            f.store
                .create_pod_for_run_owner(
                    CreatePodInput {
                        project: f.target,
                        pod,
                        name: "Pod".into(),
                        actor: Actor::Seat(f.owner),
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "create seat",
            f.store
                .create_seat_for_run(create_seat(first_seat), None, &first_input)
                .map(|_| ()),
        ),
        (
            "create mission",
            f.store
                .create_mission_for_run_owner(
                    CreateMissionInput {
                        project: f.target,
                        mission,
                        name: "Mission".into(),
                        goal: None,
                        done_condition: None,
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "create slice",
            f.store
                .create_slice_for_run_owner(
                    CreateSliceInput {
                        parent: Scope::new(f.target, Some(f.mission), None).unwrap(),
                        slice,
                        name: "Slice".into(),
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "rename seat",
            f.store
                .rename_seat_for_run_owner(
                    hull_core::RenameSeatInput {
                        project: f.target,
                        seat: f.worker,
                        name: "Changed".into(),
                        actor: Actor::Seat(f.owner),
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "rename pod",
            f.store
                .rename_pod_for_run_owner(
                    hull_core::RenamePodInput {
                        project: f.target,
                        pod: f.pod,
                        name: "Changed".into(),
                        actor: Actor::Seat(f.owner),
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "assign pod",
            f.store
                .set_seat_pod_for_run_owner(
                    hull_core::SetSeatPodInput {
                        project: f.target,
                        seat: f.worker,
                        pod: Some(f.pod),
                        actor: Actor::Seat(f.owner),
                    },
                    f.run,
                    f.owner,
                )
                .map(|_| ()),
        ),
        (
            "delegate work",
            f.store
                .create_seat_for_run(create_seat(delegated_seat), None, &delegated_input)
                .map(|_| ()),
        ),
    ];
    for (operation, result) in operations {
        assert!(
            matches!(
                result,
                Err(StoreError::Project(crate::ProjectErrorKind::Archived))
            ),
            "archived target rejects {operation}"
        );
    }

    assert!(matches!(
        f.store.rename_seat_for_run_owner(
            hull_core::RenameSeatInput {
                project: f.target,
                seat: f.worker,
                name: "Changed".into(),
                actor: Actor::Seat(f.owner),
            },
            f.run,
            SeatId::new(),
        ),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    let roster = f.store.project_roster(f.target, 10).unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(roster.seats[0].name, "Worker");
    assert_eq!(roster.seats[0].pod, None);
    assert_eq!(roster.pods[0].name, "Existing pod");
    let mission_snapshot = f.store.project_mission_snapshot(f.target).unwrap();
    assert_eq!(mission_snapshot.missions.len(), 1);
    assert_eq!(mission_snapshot.missions[0].id, f.mission);
    assert!(mission_snapshot.missions[0].slices.is_empty());
    f.store
        .with_connection(|connection| {
            let uncommitted: i64 = connection.query_row(
                "SELECT (SELECT COUNT(*) FROM pods WHERE id=?1)
                     + (SELECT COUNT(*) FROM seats WHERE id=?2)
                     + (SELECT COUNT(*) FROM missions WHERE id=?3)
                     + (SELECT COUNT(*) FROM slices WHERE id=?4)
                     + (SELECT COUNT(*) FROM tasks WHERE id IN (?5, ?6))
                     + (SELECT COUNT(*) FROM wake_intents WHERE id IN (?7, ?8))",
                rusqlite::params![
                    pod.to_string(),
                    first_seat.to_string(),
                    mission.to_string(),
                    slice.to_string(),
                    first_input.work.task.to_string(),
                    delegated_input.work.task.to_string(),
                    first_input.wake.to_string(),
                    delegated_input.wake.to_string(),
                ],
                |row| row.get(0),
            )?;
            assert_eq!(uncommitted, 0);
            Ok(())
        })
        .unwrap();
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
        .create_seat(project, worker, "Worker", "worker")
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
        .create_seat(project, worker, "Worker", "worker")
        .unwrap();
    let authority = lead_run_authority(&store, project, worker);
    let new_seat = SeatId::new();
    let input = hull_core::CreateSeatInput {
        project,
        seat: new_seat,
        name: "New seat".into(),
        role: "worker".into(),
        icon: Some("telescope".into()),
        role_prompt: Some("Review evidence carefully.".into()),
        actor: Actor::Seat(worker),
        initial_model: None,
    };
    assert!(matches!(
        store.create_seat_for_run(
            input.clone(),
            None,
            &first_work(project, new_seat, authority.run, lead)
        ),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    store
        .finish_run(authority.run, hull_core::RunState::Cancelled, worker, None)
        .unwrap();
    assert!(
        store
            .create_seat_for_run(
                input.clone(),
                None,
                &first_work(project, new_seat, authority.run, worker)
            )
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
    let work = first_work(project, new_seat, live.run, worker);
    let mut invalid_artifact = work.clone();
    invalid_artifact.execution_input.media_type = Some("text/plain".into());
    assert!(matches!(
        store.create_seat_for_run(input.clone(), None, &invalid_artifact),
        Err(StoreError::Work(
            crate::WorkErrorKind::InvalidExecutionInput
        ))
    ));
    assert!(matches!(
        store.seat_role_prompt(Some(project), new_seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let mut wrong_target = work.clone();
    wrong_target.work.owner = worker;
    assert!(matches!(
        store.create_seat_for_run(input.clone(), None, &wrong_target),
        Err(StoreError::Work(
            crate::WorkErrorKind::InvalidExecutionInput
        ))
    ));
    assert!(matches!(
        store.seat_role_prompt(Some(project), new_seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let mut invalid = input.clone();
    invalid.icon = Some("unapproved".into());
    assert!(matches!(
        store.create_seat_for_run(invalid, None, &work),
        Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Identity
        )))
    ));
    let mut invalid = input.clone();
    invalid.role_prompt = Some("  ".into());
    assert!(matches!(
        store.create_seat_for_run(invalid, None, &work),
        Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Identity
        )))
    ));
    let mut invalid = input.clone();
    invalid.role_prompt = Some("x".repeat(hull_core::MAX_SEAT_ROLE_PROMPT_BYTES + 1));
    assert!(matches!(
        store.create_seat_for_run(invalid, None, &work),
        Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Identity
        )))
    ));
    assert!(matches!(
        store.create_seat_for_run(input.clone(), Some(PodId::new()), &work),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NotFound
        )))
    ));
    assert!(matches!(
        store.seat_role_prompt(Some(project), new_seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let existing_task = hull_core::TaskId::new();
    store
        .create_task(project, existing_task, "Existing", worker)
        .unwrap();
    let mut conflicting = work.clone();
    conflicting.work.task = existing_task;
    assert!(matches!(
        store.create_seat_for_run(input.clone(), None, &conflicting),
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
    ));
    assert!(matches!(
        store.seat_role_prompt(Some(project), new_seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let pod = create_test_pod(&store, project, worker, "Review");
    store.create_seat_for_run(input, Some(pod), &work).unwrap();
    assert_eq!(
        store.task_execution_input(project, work.work.task).unwrap(),
        Some(work.execution_input.clone())
    );
    let snapshot = store.work_snapshot(project, work.work.task, 8).unwrap();
    assert_eq!(snapshot.owner, new_seat);
    assert_eq!(snapshot.state, crate::TaskState::Pending);
    assert_eq!(snapshot.execution_input.as_ref().unwrap().revision, 1);
    assert_eq!(
        store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .iter()
            .find(|seat| seat.id == new_seat)
            .unwrap()
            .pod,
        Some(pod)
    );
    assert!(
        store
            .pending_wakes_due(project, hull_core::Timestamp::now(), 10_000)
            .unwrap()
            .iter()
            .any(|wake| wake.id == work.wake
                && wake.state == hull_core::WakeState::Pending
                && wake.stop_reason.is_none()
                && wake.target
                    == hull_core::WakeTarget::Project {
                        project,
                        task: work.work.task,
                        seat: new_seat
                    })
    );
    assert_eq!(
        store
            .seat_role_prompt(Some(project), new_seat)
            .unwrap()
            .as_deref(),
        Some("Review evidence carefully.")
    );
    assert_eq!(
        store
            .seat_view_snapshot(project, 10)
            .unwrap()
            .seats
            .iter()
            .find(|seat| seat.seat == new_seat)
            .unwrap()
            .icon
            .as_deref(),
        Some("telescope")
    );
    assert!(
        store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .iter()
            .any(|seat| seat.id == new_seat)
    );
    drop(store);
    let reopened = Store::open(directory.path().join("team.sqlite3")).unwrap();
    let reopened_snapshot = reopened.work_snapshot(project, work.work.task, 8).unwrap();
    assert_eq!(reopened_snapshot.title, snapshot.title);
    assert_eq!(reopened_snapshot.execution_input, snapshot.execution_input);
    assert_eq!(reopened_snapshot.owner, snapshot.owner);
    assert_eq!(reopened_snapshot.state, snapshot.state);
    assert!(
        reopened
            .pending_wakes_due(project, hull_core::Timestamp::now(), 10_000)
            .unwrap()
            .iter()
            .any(|wake| wake.id == work.wake
                && wake.state == hull_core::WakeState::Pending
                && wake.stop_reason.is_none())
    );
    assert_eq!(
        reopened
            .seat_role_prompt(Some(project), new_seat)
            .unwrap()
            .as_deref(),
        Some("Review evidence carefully.")
    );
    assert_eq!(
        reopened
            .seat_view_snapshot(project, 10)
            .unwrap()
            .seats
            .iter()
            .find(|seat| seat.seat == new_seat)
            .unwrap()
            .icon
            .as_deref(),
        Some("telescope")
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
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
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
        .create_project(other_project, "Other project", &other_root)
        .unwrap();
    let mission = hull_core::MissionId::new();
    let other_mission = hull_core::MissionId::new();
    create_test_mission(&store, project, mission, "Lead mission");
    create_test_mission(&store, other_project, other_mission, "Other mission");
    let authority = lead_run_authority(&store, project, lead);
    let stale = lead_slice_input(project, mission, "Stale run slice");
    assert!(matches!(
        store.create_slice_for_run_owner(stale, RunId::new(), lead),
        Err(StoreError::Run(crate::RunErrorKind::NotFound))
    ));
    let input = lead_slice_input(project, mission, "Lead slice");
    store
        .create_slice_for_run_owner(input.clone(), authority.run, lead)
        .unwrap();
    assert!(matches!(
        store.create_slice_for_run_owner(input.clone(), authority.run, lead),
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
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
        .create_project(other_project, "Other project", &other_root)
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
        Err(StoreError::Work(crate::WorkErrorKind::MissionNotFound))
    ));
    assert_eq!(store.project_mission_snapshot(project).unwrap(), before);
}
