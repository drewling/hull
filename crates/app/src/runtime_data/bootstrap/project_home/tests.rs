use super::super::{ProjectRootRecoveryOutcome, ProjectSelection};
use hull_core::CommandId;
use std::fs;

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
