use super::*;

#[test]
fn busy_read_keeps_the_original_selection_token() {
    let root = std::env::temp_dir().join(format!("hull-u2b-busy-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let guards: Vec<_> = (0..MAX_ACTIVE_READS)
        .map(|_| match data.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            _ => panic!("read slot should be available"),
        })
        .collect();
    let selection = ProjectSelection::new(data.project(), CommandId::new());

    let outcome = block_on_without_tokio(data.load_project(selection));
    assert_eq!(outcome.selection, selection);
    assert!(matches!(outcome.result, Err(ProjectLoadError::Busy)));

    drop(guards);
    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn old_project_reads_are_stale_after_switch_and_reselect() {
    let mut selections = ProjectSelectionEpoch::default();
    let project = ProjectId::new();
    let first = selections.select(project);
    let other = selections.select(ProjectId::new());
    let second = selections.select(project);
    assert!(!selections.is_current(first));
    assert!(!selections.is_current(other));
    assert!(selections.is_current(second));
}

#[test]
fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
    let data = super::super::test_support::create_host_project(&host);
    let selection = ProjectSelection::new(data.project(), CommandId::new());
    let loaded = block_on_without_tokio(data.load_project(selection));
    assert!(loaded.result.is_ok());
    assert_eq!(loaded.selection, selection);

    let missing = ProjectSelection::new(ProjectId::new(), CommandId::new());
    let failed = block_on_without_tokio(data.load_project(missing));
    assert!(matches!(failed.result, Err(ProjectLoadError::Runtime(_))));
    assert_eq!(failed.selection, missing);

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("database is closed before cleanup");
}

#[test]
fn app_runtime_does_not_start_with_invalid_provider_routes() {
    let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).expect("app data directory exists");
    fs::write(root.join("provider-routes.json"), b"not valid route config")
        .expect("invalid provider routes are written");

    let Err(error) = RuntimeHost::start_at(root.clone()) else {
        panic!("invalid routes must prevent Runtime startup");
    };
    assert_eq!(error, "Provider route configuration could not be loaded");

    fs::remove_dir_all(root).expect("failed Runtime startup released the database");
}
