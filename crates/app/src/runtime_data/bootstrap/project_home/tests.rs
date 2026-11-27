use super::super::tests::block_on_without_tokio;
use super::super::{ProjectRootRecoveryOutcome, ProjectSelection};
use hull_core::CommandId;
use std::fs;
use uuid::Uuid;

#[test]
fn project_home_inbox_count_includes_more_than_one_page() {
    use hull_core::{
        Actor, DecisionHopState, DecisionRevision, DecisionRouteHop, Scope, SeatId, Timestamp,
    };
    use hull_runtime::{AdvanceDecisionRouteInput, CreateDecisionInput};
    let root = tempfile::tempdir().unwrap();
    let store = hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap();
    let project = hull_core::ProjectId::new();
    store
        .create_project(
            project,
            "Test project",
            &root.path().canonicalize().unwrap(),
        )
        .unwrap();
    let seat = SeatId::new();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    for _ in 0..101 {
        let (mut snapshot, _) = crate::decisions::test_support::fixture();
        snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
        snapshot.request.origin.requester = seat;
        let now = Timestamp::now();
        snapshot.request.route = vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ];
        let decision = snapshot.request.id;
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(seat),
                owner: seat,
                request: snapshot.request,
            })
            .unwrap();
        store
            .advance_decision_route(AdvanceDecisionRouteInput {
                decision,
                expected_revision: DecisionRevision::FIRST,
                actor: Actor::Seat(seat),
                owner: Some(seat),
                user_override_reason: None,
            })
            .unwrap();
    }
    drop(store);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let data = super::super::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Test project",
    );
    let selection = ProjectSelection::new(project, CommandId::new());
    assert_eq!(
        block_on_without_tokio(data.load_project_home(selection))
            .needs_you
            .unwrap(),
        101
    );
    drop(data);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keeps the full root-recovery lifecycle in one end-to-end test."
)]
async fn project_home_retries_missing_and_unavailable_roots_before_recovery() {
    let temp = tempfile::tempdir().expect("fixture directory is created");
    let data_dir = temp.path().join("data");
    let secondary_root = temp.path().join("secondary-root");
    fs::create_dir_all(&data_dir).expect("data directory is created");
    fs::create_dir_all(&secondary_root).expect("secondary root is created");
    let mut host =
        super::super::test_support::start_test_host(data_dir).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    data.project_contexts
        .ensure(data.project())
        .await
        .expect("baseline project context opens");
    let secondary_project = hull_core::ProjectId::new();
    data.runtime
        .create_project(
            secondary_project,
            "Secondary".to_owned(),
            secondary_root.clone(),
        )
        .await
        .expect("secondary project is created");
    let moved_root = temp.path().join("moved-secondary");
    fs::rename(&secondary_root, &moved_root).expect("secondary root is moved");

    let secondary = data.host_data().for_project(secondary_project, "Secondary");
    let selection = ProjectSelection::new(secondary_project, CommandId::new());
    let outcome = secondary.load_project_home(selection).await;

    assert_eq!(
        outcome.folder_issue,
        Some(super::super::ProjectRecoveryIssue::MissingRoot)
    );
    assert_eq!(outcome.recovery_issue, None);
    let opened = data.project_contexts.opened().await;
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].project, data.project());
    assert!(
        !data
            .project_contexts
            .discover_due_projects()
            .await
            .contains(&secondary_project),
        "observing a missing root in Project Home does not claim scheduler admission is paused"
    );

    assert!(
        data.project_contexts
            .ensure(secondary_project)
            .await
            .is_err()
    );
    assert!(matches!(
        secondary.retry_project_root_recovery().await,
        ProjectRootRecoveryOutcome::StillMissing
    ));
    assert_eq!(
        data.project_contexts
            .recovery_issue(secondary_project)
            .await,
        Some(super::super::ProjectRecoveryIssue::MissingRoot)
    );
    fs::write(&secondary_root, "not a directory")
        .expect("a file at the registered root is unavailable as a project folder");
    assert!(matches!(
        secondary.retry_project_root_recovery().await,
        ProjectRootRecoveryOutcome::StillUnavailable
    ));
    assert_eq!(
        data.project_contexts
            .recovery_issue(secondary_project)
            .await,
        Some(super::super::ProjectRecoveryIssue::RootUnavailable)
    );
    fs::remove_file(&secondary_root).expect("the invalid root fixture is removed");
    fs::rename(&moved_root, &secondary_root).expect("original project root is restored");
    assert!(
        matches!(
            secondary.retry_project_root_recovery().await,
            ProjectRootRecoveryOutcome::Recovered
        ),
        "retry completes only after context opening and startup reconciliation"
    );
    let recovered_roster = data
        .runtime
        .project_roster(secondary_project, 1)
        .await
        .expect("the original project remains registered");
    let recovered_root = recovered_roster.project.root;
    assert_eq!(
        fs::canonicalize(recovered_root).expect("recovered root resolves"),
        fs::canonicalize(&secondary_root).expect("restored fixture root resolves")
    );
    assert!(
        !data
            .project_contexts
            .discover_due_projects()
            .await
            .contains(&secondary_project),
        "successful context opening and startup reconciliation clear the scheduler pause"
    );
    let reconciled = secondary
        .load_project_home(ProjectSelection::new(secondary_project, CommandId::new()))
        .await;
    assert_eq!(reconciled.recovery_issue, None);
    assert_eq!(reconciled.folder_issue, None);
    assert_eq!(data.project_contexts.opened().await.len(), 2);

    host.shutdown_and_join();
}

#[tokio::test]
async fn project_home_keeps_archived_project_root_failure_unclassified() {
    let temp = tempfile::tempdir().expect("fixture directory is created");
    let data_dir = temp.path().join("data");
    let secondary_root = temp.path().join("secondary-root");
    fs::create_dir_all(&data_dir).expect("data directory is created");
    fs::create_dir_all(&secondary_root).expect("secondary root is created");
    let mut host =
        super::super::test_support::start_test_host(data_dir).expect("runtime host starts");
    let data = host.data();
    let secondary_project = hull_core::ProjectId::new();
    data.runtime
        .create_project(
            secondary_project,
            "Secondary".to_owned(),
            secondary_root.clone(),
        )
        .await
        .expect("secondary project is created");
    fs::remove_dir_all(&secondary_root).expect("secondary root is removed");
    data.runtime
        .archive_project(secondary_project, true)
        .await
        .expect("secondary project is archived");

    let secondary = data.for_project(secondary_project, "Secondary");
    let selection = ProjectSelection::new(secondary_project, CommandId::new());
    let outcome = secondary.load_project_home(selection).await;

    assert_eq!(outcome.folder_issue, None);
    assert_eq!(outcome.recovery_issue, None);
    host.shutdown_and_join();
}

#[test]
fn project_home_adapter_reads_active_work_with_other_home_sections() {
    let root = std::env::temp_dir().join(format!("hull-project-home-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).unwrap();
    let mut host =
        super::super::test_support::start_test_host(root.clone()).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let entry = block_on_without_tokio(data.load_project(selection));
    assert_eq!(entry.selection, selection);
    assert!(
        entry.result.is_ok(),
        "project entry succeeds before Home loads"
    );
    let outcome = block_on_without_tokio(data.load_project_home(selection));
    assert_eq!(outcome.selection, selection);
    let roster = outcome.roster.expect("project metadata loads");
    assert_eq!(roster.project.id, data.project());
    assert_ne!(roster.project.name, "");
    assert!(matches!(roster.pods.as_slice(), []));
    let active_work = outcome.active_work.expect("active-work projection loads");
    assert_eq!(active_work.project, data.project());
    assert_eq!(active_work.items, Vec::new());
    assert!(!active_work.has_more);
    let missions = outcome.mission_tree.expect("project missions load");
    assert_eq!(missions.project, data.project());
    assert!(matches!(missions.missions.as_slice(), []));
    let seats = outcome.seat_view.unwrap().seats;
    assert_eq!(seats.len(), 1);
    assert_eq!(seats[0].display_name, "Lead");
    let original_lead = seats[0].seat;
    assert_eq!(outcome.lead_designation.unwrap().seat, Some(original_lead));
    assert_eq!(outcome.needs_you.unwrap(), 0);

    host.shutdown_and_join();
    let _test_result = fs::remove_dir_all(root);
}
