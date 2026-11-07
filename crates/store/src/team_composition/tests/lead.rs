use super::*;

struct LeadRunAuthority {
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
}

fn lead_run_authority(store: &Store, project: ProjectId, lead: SeatId) -> LeadRunAuthority {
    let task = hull_core::TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Manage the team",
            hull_core::QueueItemId::new(),
            lead,
        )
        .unwrap();
    let fence = store
        .acquire_owner(
            project,
            lead,
            "lead-authority-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    let source_revision = hull_core::SourceRevision::new(
        hull_core::ProjectRelativePath::new("instructions.md").unwrap(),
        hull_core::ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            hull_core::RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
        )
        .unwrap();
    let attempt = hull_core::AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();
    LeadRunAuthority {
        run,
        attempt,
        fence,
    }
}

fn create_lead_project(store: &Store, project: ProjectId, lead: SeatId) {
    store
        .create_project(CommandId::new(), project, "Lead authority test")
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
fn revoked_lead_cannot_mutate_pod_after_effect_intent() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, project, lead);
    let authority = lead_run_authority(&store, project, lead);
    store
        .record_project_lead_effect_intent(
            CommandId::new(),
            authority.run,
            authority.attempt,
            hull_core::EffectId::new(),
            hull_core::ToolCallId::new(),
            "project.create_pod",
            hull_core::ContentHash::sha256(br#"{"name":"Late pod"}"#),
            authority.fence,
            project,
        )
        .unwrap();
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
            authority.fence,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    assert_eq!(store.project_roster(project, 10).unwrap().pods, Vec::new());
}

#[test]
fn lead_mission_creation_replays_after_store_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let store_path = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, project, lead);
    let authority = lead_run_authority(&store, project, lead);
    store
        .record_project_lead_effect_intent(
            CommandId::new(),
            authority.run,
            authority.attempt,
            hull_core::EffectId::new(),
            hull_core::ToolCallId::new(),
            "project.create_mission",
            hull_core::ContentHash::sha256(br#"{"name":"Lead mission"}"#),
            authority.fence,
            project,
        )
        .unwrap();
    let mission_input = CreateMissionInput {
        command_id: CommandId::new(),
        project,
        mission: hull_core::MissionId::new(),
        name: "Lead mission".to_owned(),
        goal: None,
        done_condition: None,
    };
    let mission_receipt = store
        .create_mission_for_lead(mission_input.clone(), authority.run, authority.fence)
        .unwrap();
    let run = authority.run;
    let fence = authority.fence;
    drop(store);
    let store = Store::open(&store_path).unwrap();
    assert_eq!(
        store
            .create_mission_for_lead(mission_input.clone(), run, fence)
            .unwrap(),
        mission_receipt
    );
    assert!(matches!(
        store.create_mission_for_lead(
            CreateMissionInput {
                name: "Changed mission".to_owned(),
                ..mission_input.clone()
            },
            run,
            fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    let event = store
        .events_after(project, hull_core::EventCursor::ZERO, 20)
        .unwrap()
        .events
        .into_iter()
        .find(|event| event.aggregate == AggregateId::Mission(mission_input.mission))
        .expect("lead mission creation must be recorded");
    assert_eq!(event.actor, Actor::Seat(lead));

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
            fence,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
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
fn lead_slice_creation_checks_parent_fence_and_replays_with_seat_attribution() {
    let directory = tempfile::tempdir().unwrap();
    let store_path = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, project, lead);
    store
        .create_project(CommandId::new(), other_project, "Other project")
        .unwrap();
    let mission = hull_core::MissionId::new();
    let other_mission = hull_core::MissionId::new();
    create_test_mission(&store, project, mission, "Lead mission");
    create_test_mission(&store, other_project, other_mission, "Other mission");
    let authority = lead_run_authority(&store, project, lead);
    assert!(
        store
            .create_slice_for_lead(
                lead_slice_input(project, mission, "Stale run slice"),
                RunId::new(),
                authority.fence,
            )
            .is_err()
    );
    let input = lead_slice_input(project, mission, "Lead slice");
    let receipt = store
        .create_slice_for_lead(input.clone(), authority.run, authority.fence)
        .unwrap();
    assert_eq!(
        store
            .create_slice_for_lead(input.clone(), authority.run, authority.fence)
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.create_slice_for_lead(
            CreateSliceInput {
                name: "Changed slice".to_owned(),
                ..input.clone()
            },
            authority.run,
            authority.fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        store.create_slice_for_lead(
            lead_slice_input(other_project, other_mission, "Foreign slice"),
            authority.run,
            authority.fence,
        ),
        Err(StoreError::ProjectLeadUnavailable)
    ));
    let event = store
        .events_after(project, hull_core::EventCursor::ZERO, 30)
        .unwrap()
        .events
        .into_iter()
        .find(|event| event.aggregate == AggregateId::Slice(input.slice))
        .expect("lead slice creation must be recorded");
    assert_eq!(event.actor, Actor::Seat(lead));

    let run = authority.run;
    let fence = authority.fence;
    drop(store);
    let store = Store::open(&store_path).unwrap();
    assert_eq!(
        store
            .create_slice_for_lead(input.clone(), run, fence)
            .unwrap(),
        receipt
    );
    store
        .revoke_project_lead(CommandId::new(), project, lead)
        .unwrap();
    assert!(matches!(
        store.create_slice_for_lead(lead_slice_input(project, mission, "Late slice"), run, fence),
        Err(StoreError::ProjectLeadUnavailable)
    ));
}

#[test]
fn lead_slice_creation_rejects_mission_from_another_project() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let lead = SeatId::new();
    create_lead_project(&store, project, lead);
    store
        .create_project(CommandId::new(), other_project, "Other project")
        .unwrap();
    let other_mission = hull_core::MissionId::new();
    store
        .create_mission(crate::CreateMissionInput {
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
            authority.fence,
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
