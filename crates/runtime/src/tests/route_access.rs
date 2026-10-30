use super::*;

#[test]
fn selected_route_snapshot_rejects_missing_entries_and_poisoned_registry() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let selected = RouteId::from("scripted-route");
    assert!(matches!(
        runtime.route_provider_snapshot(&RouteId::from("missing")),
        Err(RuntimeError::UnknownRoute)
    ));
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .providers
        .clear();
    assert!(matches!(
        runtime.route_provider_snapshot(&selected),
        Err(RuntimeError::UnknownRoute)
    ));
    let poisoned = runtime.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = poisoned.inner.route_registry.write().unwrap();
            panic!("deliberately poison the test registry");
        })
        .join()
        .is_err()
    );
    assert!(matches!(
        runtime.route_provider_snapshot(&selected),
        Err(RuntimeError::UnknownRoute)
    ));
    assert!(matches!(
        runtime.route_registry_snapshot(),
        Err(RuntimeError::UnknownRoute)
    ));
}

#[test]
fn selected_route_snapshot_stays_coherent_across_registry_replacement() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let selected = RouteId::from("scripted-route");
    let original = runtime.route_registry_snapshot().unwrap();
    let mut replacement = original.clone();
    let route = replacement.routes.get_mut(&selected).unwrap();
    route.model = "replacement".to_owned();
    replacement.providers.get_mut(&route.provider).unwrap().name = route.model.clone();
    let mut original = original;
    let route = original.routes.get_mut(&selected).unwrap();
    original.providers.get_mut(&route.provider).unwrap().name = route.model.clone();
    *runtime.inner.route_registry.write().unwrap() = original.clone();
    let start = Arc::new(std::sync::Barrier::new(2));
    let writer_runtime = runtime.clone();
    let writer_start = start.clone();
    let writer = std::thread::spawn(move || {
        writer_start.wait();
        for index in 0..2_000 {
            *writer_runtime.inner.route_registry.write().unwrap() = if index % 2 == 0 {
                replacement.clone()
            } else {
                original.clone()
            };
            std::thread::yield_now();
        }
    });
    start.wait();
    for _ in 0..2_000 {
        let (route, provider) = runtime.route_provider_snapshot(&selected).unwrap();
        assert_eq!(route.provider, provider.id);
        assert_eq!(route.model, provider.name);
        std::thread::yield_now();
    }
    writer.join().unwrap();
}
