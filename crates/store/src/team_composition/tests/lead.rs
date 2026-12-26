use super::*;
use crate::test_support::{add_seat, begin_run};
use hull_core::Scope;

fn lead_run(store: &Store, project: ProjectId, lead: SeatId) -> RunId {
    let task = hull_core::TaskId::new();
    store
        .create_task(project, task, "Manage the team", lead)
        .unwrap();
    begin_run(store, hull_core::RunTarget::Project { project, task }, lead)
}

fn worker_input(project: ProjectId, actor: SeatId, seat: SeatId) -> hull_core::CreateSeatInput {
    hull_core::CreateSeatInput {
        project,
        seat,
        name: "New seat".into(),
        role: "worker".into(),
        icon: None,
        role_prompt: None,
        actor: Actor::Seat(actor),
        initial_model: None,
        checkout: None,
        first_brief: None,
    }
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
    owner_project: ProjectId,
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
    let run = lead_run(&store, source, owner);
    store.set_project_archived(target, true).unwrap();
    ArchivedTarget {
        _directory: directory,
        store,
        target,
        owner,
        owner_project: source,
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
    let mission = hull_core::MissionId::new();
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
                .create_seat_for_run(
                    worker_input(f.target, f.owner, first_seat),
                    None,
                    (f.run, f.owner),
                )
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
    let uncommitted: i64 = crate::test_support::scalar(
        &f.store,
        "SELECT (SELECT COUNT(*) FROM pods WHERE id=?1)
             + (SELECT COUNT(*) FROM seats WHERE id=?2)
             + (SELECT COUNT(*) FROM missions WHERE id=?3)",
        rusqlite::params![pod.to_string(), first_seat.to_string(), mission.to_string()],
    );
    assert_eq!(uncommitted, 0);
}

#[test]
fn non_designated_member_can_create_a_pod() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let worker = add_seat(&store, project, "Worker");
    let run = lead_run(&store, project, worker);
    store
        .create_pod_for_run_owner(
            CreatePodInput {
                project,
                pod: PodId::new(),
                name: "Late pod".to_owned(),
                actor: Actor::Seat(worker),
            },
            run,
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
    let worker = add_seat(&store, project, "Worker");
    let run = lead_run(&store, project, worker);
    let new_seat = SeatId::new();
    let input = hull_core::CreateSeatInput {
        icon: Some("telescope".into()),
        role_prompt: Some("Review evidence carefully.".into()),
        ..worker_input(project, worker, new_seat)
    };
    assert!(matches!(
        store.create_seat_for_run(input.clone(), None, (run, lead)),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    store
        .finish_run(run, hull_core::RunState::Cancelled, worker, None)
        .unwrap();
    assert!(
        store
            .create_seat_for_run(input.clone(), None, (run, worker))
            .is_err()
    );
    let listed = |store: &Store| {
        store
            .project_roster(project, 10)
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.id == new_seat)
    };
    assert!(listed(&store).is_none());
    let work = (lead_run(&store, project, worker), worker);
    let too_long = Some("x".repeat(hull_core::MAX_SEAT_ROLE_PROMPT_BYTES + 1));
    let with = |change: &dyn Fn(&mut hull_core::CreateSeatInput)| {
        let mut invalid = input.clone();
        change(&mut invalid);
        invalid
    };
    use crate::SeatInputKind::{FirstBrief, Identity};
    let invalid = [
        (
            with(&|seat| seat.icon = Some("unapproved".into())),
            Identity,
        ),
        (with(&|seat| seat.role_prompt = Some("  ".into())), Identity),
        (with(&|seat| seat.role_prompt = too_long.clone()), Identity),
        (
            with(&|seat| seat.first_brief = Some("  ".into())),
            FirstBrief,
        ),
        (
            with(&|seat| seat.first_brief = too_long.clone()),
            FirstBrief,
        ),
    ];
    for (invalid, expected) in invalid {
        assert!(matches!(
            store.create_seat_for_run(invalid, None, work),
            Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(kind))) if kind == expected
        ));
    }
    assert!(matches!(
        store.create_seat_for_run(input.clone(), Some(PodId::new()), work),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NotFound
        )))
    ));
    assert!(matches!(
        store.seat_role_prompt(Some(project), new_seat),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let pod = create_test_pod(&store, project, worker, "Review");
    store.create_seat_for_run(input, Some(pod), work).unwrap();
    assert_eq!(listed(&store).unwrap().pod, Some(pod));
    drop(store);
    let reopened = Store::open(directory.path().join("team.sqlite3")).unwrap();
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
    let run = lead_run(&store, project, lead);
    let mission_input = CreateMissionInput {
        project,
        mission: hull_core::MissionId::new(),
        name: "Lead mission".to_owned(),
        goal: None,
        done_condition: None,
    };
    store
        .create_mission_for_run_owner(mission_input.clone(), run, lead)
        .unwrap();
    assert!(matches!(
        store.create_mission_for_run_owner(mission_input.clone(), run, lead),
        Err(StoreError::Persistence(crate::PersistenceError::Sqlite(_)))
    ));
    drop(store);
    let store = Store::open(&store_path).unwrap();
    let snapshot = store.project_mission_snapshot(project).unwrap();
    assert_eq!(snapshot.missions.len(), 1);
    assert_eq!(snapshot.missions[0].id, mission_input.mission);
    assert_eq!(snapshot.missions[0].name, mission_input.name);
}

#[test]
fn a_new_seat_runs_nothing_and_its_brief_leads_its_first_task_only() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("brief.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let run = lead_run(&store, project, lead);
    let seat = SeatId::new();
    let mut input = worker_input(project, lead, seat);
    input.first_brief = Some("You review evidence.".into());
    store.create_seat_for_run(input, None, (run, lead)).unwrap();
    assert!(
        store
            .pending_wakes_due(project, hull_core::Timestamp::now(), 10_000)
            .unwrap()
            .iter()
            .all(|wake| !matches!(
                wake.target,
                hull_core::WakeTarget::Project { seat: target, .. } if target == seat
            ))
    );
    let text = |messages: &[hull_core::Message]| -> Vec<String> {
        messages
            .iter()
            .flat_map(|message| message.content())
            .filter_map(|block| match block {
                hull_core::ContentBlock::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let assign = |title: &str, request: &str| {
        let task = hull_core::TaskId::new();
        store
            .create_task_with_input(crate::CreateTaskWithInput {
                project,
                task,
                title: title.into(),
                owner: seat,
                input: vec![hull_core::Message::from_text(
                    hull_core::Role::User,
                    request,
                )],
            })
            .unwrap();
        store.task_input(project, task).unwrap().unwrap()
    };
    let first = assign("First", "Check the ledger.");
    assert_eq!(
        first.len(),
        1,
        "a delegated delivery has one pending message"
    );
    assert_eq!(text(&first), ["You review evidence.", "Check the ledger."]);
    let second = assign("Second", "Check the receipts.");
    assert_eq!(text(&second), ["Check the receipts."]);
}

#[test]
fn removing_a_sender_keeps_a_queued_recipient_brief() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("removed-sender.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, directory.path(), project, lead);
    let run = lead_run(&store, project, lead);
    let sender = add_seat(&store, project, "Sender");
    let recipient = SeatId::new();
    let mut input = worker_input(project, lead, recipient);
    input.first_brief = Some("Keep this brief.".into());
    store.create_seat_for_run(input, None, (run, lead)).unwrap();
    let task = hull_core::TaskId::new();
    let pending =
        crate::test_support::pending(recipient, sender, Some((project, task)), "Review this.");
    let message = pending.id;
    let input = hull_core::Message::new(
        message,
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Message from Sender (a teammate on this project):\n\nReview this.".into(),
        }],
    )
    .with_sender_label("Lead authority test / Sender".into());
    let work = hull_core::CreateWorkInput {
        task,
        scope: hull_core::Scope::of_project(project),
        owner: recipient,
        title: "Review".into(),
        outcome: "Reviewed".into(),
        done_condition: Some("Review complete".into()),
        input: vec![input],
    };
    store
        .insert_pending_message(&pending, Some((&work, None)))
        .unwrap();
    store
        .remove_seat_for_run_owner(project, sender, run, lead, || false)
        .unwrap();
    let input = store.task_input(project, task).unwrap().unwrap();
    let text: Vec<_> = input[0]
        .content()
        .iter()
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        text,
        [
            "Keep this brief.",
            "Message from Sender (removed):\n\nReview this."
        ]
    );
}

#[test]
fn unused_team_objects_are_removed_but_referenced_ones_are_refused() {
    let f = archived_target();
    f.store.set_project_archived(f.target, false).unwrap();
    let pod = hull_core::TeamObject::Pod(f.pod);
    // Removing a pod ungroupes its seats in the same transaction.
    f.store
        .set_seat_pod(hull_core::SetSeatPodInput {
            project: f.target,
            seat: f.worker,
            pod: Some(f.pod),
            actor: Actor::Seat(f.worker),
        })
        .unwrap();
    assert_eq!(
        f.store
            .remove_team_object(f.target, pod, f.run, f.owner)
            .unwrap(),
        crate::TeamObjectRemoval::Deleted
    );
    assert_eq!(
        f.store.project_roster(f.target, 10).unwrap().seats[0].pod,
        None
    );
    // Finished slices leave with their mission.
    let slice = lead_slice_input(f.target, f.mission, "Part");
    f.store.create_slice(slice).unwrap();
    let mission = hull_core::TeamObject::Mission(f.mission);
    // Another project's run owner cannot reach them by ID, and nothing was removed.
    assert!(matches!(
        f.store
            .remove_team_object(f.owner_project, mission, f.run, f.owner),
        Err(StoreError::Work(crate::WorkErrorKind::MissionNotFound))
    ));
    f.store
        .remove_team_object(f.target, mission, f.run, f.owner)
        .unwrap();
    assert!(matches!(
        f.store
            .remove_team_object(f.target, mission, f.run, f.owner),
        Err(StoreError::Work(crate::WorkErrorKind::MissionNotFound))
    ));
}

#[test]
fn finished_scope_retires_without_losing_work_on_reopen() {
    use hull_core::{ArtifactRef, ContentHash, ProjectRelativePath, TeamObject};
    let f = archived_target();
    f.store.set_project_archived(f.target, false).unwrap();
    let part = lead_slice_input(f.target, f.mission, "Part");
    let slice = part.slice;
    f.store.create_slice(part).unwrap();
    let task = hull_core::TaskId::new();
    let work = hull_core::CreateWorkInput {
        task,
        scope: Scope::new(f.target, Some(f.mission), Some(slice)).unwrap(),
        title: "Proof".into(),
        outcome: "Verified".into(),
        done_condition: Some("Saved".into()),
        owner: f.worker,
        input: vec![hull_core::Message::from_text(
            hull_core::Role::User,
            "Check proof",
        )],
    };
    f.store.create_work(work.clone()).unwrap();
    let remove = |object| f.store.remove_team_object(f.target, object, f.run, f.owner);
    assert!(matches!(remove(TeamObject::Slice(slice)),
        Err(StoreError::Team(crate::TeamErrorKind::ObjectInUse(usage))) if usage.tasks == 1));
    f.store
        .complete_work_with_evidence(
            task,
            f.worker,
            vec![ArtifactRef {
                path: ProjectRelativePath::new("proof.txt").unwrap(),
                content_hash: ContentHash::sha256(b"done"),
                media_type: None,
            }],
        )
        .unwrap();
    let before = f.store.work_snapshot(f.target, task, 10).unwrap();
    for object in [TeamObject::Slice(slice), TeamObject::Mission(f.mission)] {
        assert_eq!(remove(object).unwrap(), crate::TeamObjectRemoval::Retired);
    }
    drop(f.store);
    let store = Store::open(f._directory.path().join("archived.sqlite3")).unwrap();
    assert!(
        store
            .project_mission_snapshot(f.target)
            .unwrap()
            .missions
            .is_empty()
    );
    assert_eq!(store.work_snapshot(f.target, task, 10).unwrap(), before);
    assert!(
        store
            .delegation_scope(f.target, f.mission)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.create_work(hull_core::CreateWorkInput {
            task: hull_core::TaskId::new(),
            ..work
        }),
        Err(StoreError::Work(crate::WorkErrorKind::MissionNotFound))
    ));
}
