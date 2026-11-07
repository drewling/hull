use super::*;
use hull_core::ProjectRelativePath;

struct GatedFailure {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl hull_providers::Provider for GatedFailure {
    fn capabilities(&self, _: &Route) -> hull_providers::CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _: ProviderRequest,
        _: CancellationToken,
    ) -> hull_providers::ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move {
            self.started.notify_one();
            self.release.notified().await;
            Err(ProviderError::Transient)
        })
    }
}

struct PendingProvider;

impl hull_providers::Provider for PendingProvider {
    fn capabilities(&self, _: &Route) -> hull_providers::CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _: ProviderRequest,
        _: CancellationToken,
    ) -> hull_providers::ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async { Ok(Box::pin(futures_util::stream::pending()) as ProviderStream) })
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "This reproduces the ordered provider, SQLite, and shutdown scheduling boundary end to end."
)]
#[tokio::test]
async fn shutdown_cancel_active_reloads_attempt_after_fallback_lock_wait() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let routes = ["first", "second"]
        .into_iter()
        .map(|name| {
            Route::new(
                RouteId::from(name),
                ProviderId::from(name),
                "https://example.invalid",
                "fixture",
                None,
                hull_providers::RouteCapabilities {
                    required: [Capability::Streaming].into_iter().collect(),
                    available: [Capability::Streaming].into_iter().collect(),
                },
            )
        })
        .collect();
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        routes,
        vec![
            ProviderRegistration {
                id: ProviderId::from("first"),
                name: "first".into(),
                adapter: Arc::new(GatedFailure {
                    started: started.clone(),
                    release: release.clone(),
                }),
            },
            ProviderRegistration {
                id: ProviderId::from("second"),
                name: "second".into(),
                adapter: Arc::new(PendingProvider),
            },
        ],
    )
    .unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "shutdown-fallback-race".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Shutdown fallback owner".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "shutdown fallback race".into(),
            queue_item: QueueItemId::new(),
            owner,
        })
        .await
        .unwrap();

    let mut generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(RuntimeCommand::GenerateRoutes {
                    command_id: CommandId::new(),
                    run,
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    owner,
                    routes: vec![
                        (AttemptId::new(), RouteId::from("first")),
                        (AttemptId::new(), RouteId::from("second")),
                    ],
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/test.toml").unwrap(),
                        ContentHash::sha256(b"shutdown fallback race"),
                    ),
                    messages: Vec::new(),
                    max_output_tokens: Some(1),
                })
                .await
        })
    };
    tokio::select! {
        () = started.notified() => {}
        result = &mut generation => {
            panic!("generation ended before provider start: {result:?}");
        }
        () = tokio::time::sleep(std::time::Duration::from_secs(3)) => {
            generation.abort();
            let result = generation.await;
            panic!("provider did not start before timeout: {result:?}");
        }
    }
    let finalization = runtime
        .inner
        .active
        .lock()
        .unwrap()
        .get(&run)
        .unwrap()
        .finalization
        .clone();
    let held = finalization.lock().await;
    release.notify_one();
    // On this single-thread Tokio runtime, let generation enqueue first on the fair mutex.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    let shutdown = {
        let runtime = runtime.clone();
        tokio::spawn(async move { runtime.shutdown(ShutdownMode::CancelActive).await })
    };
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    drop(held);
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), shutdown)
        .await
        .unwrap()
        .unwrap();
    if result.is_err() {
        generation.abort();
    }
    assert!(
        result.is_ok(),
        "shutdown used a stale pre-fallback attempt: {result:?}"
    );
    assert!(matches!(
        generation.await.unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
}
