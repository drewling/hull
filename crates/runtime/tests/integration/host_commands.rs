use hull_core::RunId;
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn},
};
use std::sync::Arc;

async fn setup(root: &std::path::Path) -> (Runtime, Arc<ScriptedProvider>) {
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let route = Route::new(
        RouteId::from("route"),
        ProviderId::from("provider"),
        "https://example.invalid",
        "model",
        None,
    );
    let runtime = Runtime::open_with_tools(
        root,
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("provider"),
            name: "provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::skill(root)],
        None,
    )
    .await
    .unwrap();
    (runtime, provider)
}

fn input(runtime: &Runtime, text: &str, run: RunId) -> DeliverSeatMessageInput {
    crate::chat_input(runtime.hull_seat_id(), "route", run, text)
}

#[tokio::test]
async fn missing_home_discovery_does_not_invent_a_user_skill_root() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, provider) = setup(root.path()).await;
    let registry = runtime.host_command_registry(None).await.unwrap();
    assert!(registry.entries().iter().any(|entry| entry.name == "help"));
    assert!(registry.entries().iter().all(|entry| {
        entry.scope.is_none()
            && entry
                .source
                .as_ref()
                .is_none_or(|source| source.to_string_lossy().starts_with("hull:skill/"))
    }));
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_command_file_reference_is_rejected_without_project_and_does_not_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("review.md"), "Review @notes.txt").unwrap();
    let (runtime, provider) = setup(root.path()).await;
    assert!(
        runtime
            .send_to_seat_with_cancellation(
                input(&runtime, "/review", RunId::new()),
                tokio_util::sync::CancellationToken::new()
            )
            .await
            .is_err()
    );
    assert_eq!(provider.request_count(), 0);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
