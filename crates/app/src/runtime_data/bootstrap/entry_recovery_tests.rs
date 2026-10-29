use super::{CommandId, ProjectSelection, RuntimeHost, block_on_without_tokio};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, ContentHash, EffectId, ProjectId, ProjectRelativePath,
    QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp, ToolCallId,
};
use hull_runtime::Store;

/// A durable intent without settlement represents an external effect whose outcome is unknown.
/// No provider or external process is launched by this fixture.
fn seed_uncertain_effect(root: &std::path::Path) -> (ProjectId, SeatId) {
    let folder = root.join("project");
    std::fs::create_dir(&folder).unwrap();
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    store
        .create_project_with_root(CommandId::new(), project, "Recovery", &folder)
        .unwrap();
    let seat = SeatId::new();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Uncertain operation",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "bootstrap-recovery-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"recovery fixture"),
    );
    let run = RunId::new();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture".into(),
                model: "fixture".into(),
                source_revision,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            ToolCallId::new(),
            "fixture.uncertain",
            ContentHash::sha256(b"{}"),
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (project, seat)
}

#[test]
fn explicit_entry_keeps_uncertain_recovery_readable_without_provisioning_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let (project, worker) = seed_uncertain_effect(root.path());
    // No saved selection: this is explicit entry into an existing project, not startup selection.
    for _ in 0..2 {
        let mut host = RuntimeHost::start_at(root.path().to_path_buf()).unwrap();
        assert!(host.selected_project_data().is_none());
        let data = host.data().for_project(project, "Recovery");
        let selection = ProjectSelection::new(project, CommandId::new());
        let snapshot = block_on_without_tokio(data.load_project(selection))
            .result
            .unwrap();
        assert_eq!(snapshot.seats.len(), 1);
        assert_eq!(
            snapshot.seats[0].seat, worker,
            "recovery must not create a default lead"
        );
        let home = block_on_without_tokio(data.load_project_home(selection));
        assert_eq!(
            home.recovery_issue,
            Some(super::super::ProjectRecoveryIssue::StartupRecoveryPaused)
        );
        assert!(home.metadata.is_ok(), "paused recovery remains readable");
        assert!(home.lead_designation.unwrap().seat.is_none());
        drop(data);
        host.shutdown_and_join();
    }
}
