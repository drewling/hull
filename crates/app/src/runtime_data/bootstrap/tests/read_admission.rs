use super::*;

#[test]
fn busy_read_keeps_the_original_selection_token() {
    let root = std::env::temp_dir().join(format!("hull-u2b-busy-{}", Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("runtime host starts");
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
fn real_sqlite_snapshot_runs_from_a_non_tokio_executor_and_drains_on_shutdown() {
    let root = std::env::temp_dir().join(format!("hull-u2b-{}", Uuid::now_v7()));
    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("runtime host starts");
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
fn app_runtime_starts_without_invalid_provider_routes_and_preserves_the_file() {
    let root = std::env::temp_dir().join(format!("hull-invalid-routes-{}", Uuid::now_v7()));
    fs::create_dir_all(&root).expect("app data directory exists");
    let route_path = root.join("provider-routes.json");
    fs::write(&route_path, b"not valid route config").expect("invalid provider routes are written");

    let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
        .expect("an invalid provider file does not prevent host startup");
    let data = host.data();
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::Unavailable {
            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert_eq!(fs::read(&route_path).unwrap(), b"not valid route config");

    drop(data);
    host.shutdown_and_join();
    drop(host);
    fs::remove_dir_all(root).expect("the database is closed before cleanup");
}
