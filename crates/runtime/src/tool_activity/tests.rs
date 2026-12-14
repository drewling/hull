use super::{ToolActivityPhase, ToolActivityRegistry};
use hull_core::{AttemptId, RunId, ToolCallId};
use std::sync::Arc;

#[tokio::test]
async fn skill_destination_requires_a_live_presenter_and_render_acknowledgement() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let cancellation = tokio_util::sync::CancellationToken::new();
    assert!(
        !registry
            .present_skill_install(run, "/scratch/skill".into(), &cancellation)
            .await
    );
    let mut subscription = registry.prepare(run).unwrap();
    let presenter = subscription.skill_install_presenter();
    let mut presentations = subscription.take_skill_install_presentations().unwrap();
    assert!(
        !registry
            .present_skill_install(run, "/scratch/skill".into(), &cancellation)
            .await
    );
    presenter.set_available(true);
    let pending = {
        let registry = registry.clone();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            registry
                .present_skill_install(run, "/scratch/skill".into(), &cancellation)
                .await
        })
    };
    let request = presentations.recv().await.unwrap();
    assert_eq!(request.destination(), "/scratch/skill");
    assert!(!pending.is_finished());
    assert!(
        !registry
            .present_skill_install(run, "/scratch/other".into(), &cancellation)
            .await
    );
    request.acknowledge();
    presenter.set_available(false);
    assert!(
        pending.await.unwrap(),
        "dismissal after the frame cannot undo acknowledgement"
    );
    presenter.set_available(true);
    let pending = {
        let registry = registry.clone();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            registry
                .present_skill_install(run, "/scratch/skill".into(), &cancellation)
                .await
        })
    };
    let stale = presentations.recv().await.unwrap();
    presenter.set_available(false);
    assert!(
        !pending.await.unwrap(),
        "revocation wins before acknowledgement"
    );
    presenter.set_available(true);
    let pending = {
        let registry = registry.clone();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            registry
                .present_skill_install(run, "/scratch/other".into(), &cancellation)
                .await
        })
    };
    let current = presentations.recv().await.unwrap();
    stale.acknowledge();
    assert!(
        !pending.is_finished(),
        "a stale frame cannot acknowledge a newer request"
    );
    current.acknowledge();
    assert!(pending.await.unwrap());
    let cancel_pending = tokio_util::sync::CancellationToken::new();
    let pending = {
        let registry = registry.clone();
        let cancellation = cancel_pending.clone();
        tokio::spawn(async move {
            registry
                .present_skill_install(run, "/scratch/skill".into(), &cancellation)
                .await
        })
    };
    let request = presentations.recv().await.unwrap();
    cancel_pending.cancel();
    assert!(!pending.await.unwrap(), "cancellation releases the wait");
    drop(request);
    let pending = {
        let registry = registry.clone();
        let cancellation = cancellation.clone();
        tokio::spawn(async move {
            registry
                .present_skill_install(run, "/scratch/skill".into(), &cancellation)
                .await
        })
    };
    let request = presentations.recv().await.unwrap();
    drop(subscription);
    assert!(
        !pending.await.unwrap(),
        "closing the observer revokes presentation"
    );
    drop(request);
}

#[test]
fn descriptions_are_fixed_and_unknown_names_are_redacted() {
    assert_eq!(
        super::description("project.list_active_work"),
        Some("Checking active work")
    );
    assert_eq!(
        super::description("project.list_retained_worktrees"),
        Some("Checking retained worktrees")
    );
    assert_eq!(
        super::description("project.read_file"),
        Some("Reading a file")
    );
    for name in [
        "",
        "mcp__private_server__private_tool",
        "project.read_file /private/secret",
        "project.read_file\nsecret",
    ] {
        assert_eq!(super::description(name), None);
    }
}

#[test]
fn overlapping_calls_have_generic_descriptions_until_one_remains() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    let subscription = registry.prepare(run).expect("new run observer");
    assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
    assert_eq!(subscription.snapshot().active_call_count, 0);

    let first_call = ToolCallId::new();
    let second_call = ToolCallId::new();
    let first = registry
        .begin(run, attempt, first_call, Some("Reading a file".into()))
        .expect("first call");
    assert_eq!(
        subscription.snapshot().description.as_deref(),
        Some("Reading a file")
    );
    let second = registry
        .begin(run, attempt, second_call, Some("Sending a message".into()))
        .expect("second call");
    assert_eq!(subscription.snapshot().active_call_count, 2);
    assert_eq!(
        subscription.snapshot().description,
        None,
        "overlap is generic"
    );
    drop(first);
    assert_eq!(subscription.snapshot().active_call_count, 1);
    assert_eq!(
        subscription.snapshot().description.as_deref(),
        Some("Sending a message")
    );
    drop(second);
    assert_eq!(subscription.snapshot().active_call_count, 0);
    assert_eq!(subscription.snapshot().description, None);
}
