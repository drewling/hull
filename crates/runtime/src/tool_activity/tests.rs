use super::{ToolActivityPhase, ToolActivityRegistry};
use hull_core::{AttemptId, RunId, ToolCallId};
use std::sync::Arc;

#[tokio::test]
async fn fast_skill_request_waits_for_expected_view_attachment() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let mut subscription = registry.prepare(run).unwrap();
    subscription.expect_skill_install_presenter();
    let presenter = subscription.skill_install_presenter();
    let mut presentations = subscription.take_skill_install_presentations().unwrap();
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let pending = {
        let registry = registry.clone();
        tokio::spawn(async move {
            started.send(()).unwrap();
            registry
                .present_skill_install(
                    run,
                    "/scratch/skill".into(),
                    &tokio_util::sync::CancellationToken::new(),
                )
                .await
        })
    };
    started_rx.await.unwrap();
    tokio::task::yield_now().await;
    assert!(
        !pending.is_finished(),
        "dispatch waits for the expected view, not a timer"
    );
    presenter.set_available(true);
    let request = presentations.recv().await.unwrap();
    assert!(!pending.is_finished());
    request.acknowledge();
    assert!(pending.await.unwrap());
}

#[tokio::test]
async fn unavailable_or_cancelled_expected_presenter_does_not_wait_for_a_view() {
    for cancel in [false, true] {
        let registry = Arc::new(ToolActivityRegistry::default());
        let run = RunId::new();
        let subscription = registry.prepare(run).unwrap();
        subscription.expect_skill_install_presenter();
        let presenter = subscription.skill_install_presenter();
        let cancellation = tokio_util::sync::CancellationToken::new();
        let (started, started_rx) = tokio::sync::oneshot::channel();
        let pending = {
            let registry = registry.clone();
            let cancellation = cancellation.clone();
            tokio::spawn(async move {
                started.send(()).unwrap();
                registry
                    .present_skill_install(run, "/scratch/skill".into(), &cancellation)
                    .await
            })
        };
        started_rx.await.unwrap();
        if cancel {
            cancellation.cancel();
        } else {
            presenter.set_available(false);
        }
        assert!(!pending.await.unwrap());
    }
}

#[tokio::test]
async fn unattached_skill_presenter_is_released_without_a_write() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let subscription = registry.prepare(run).unwrap();
    subscription.expect_skill_install_presenter();
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let pending = {
        let registry = registry.clone();
        tokio::spawn(async move {
            started.send(()).unwrap();
            registry
                .present_skill_install(
                    run,
                    "/scratch/skill".into(),
                    &tokio_util::sync::CancellationToken::new(),
                )
                .await
        })
    };
    started_rx.await.unwrap();
    drop(subscription);
    assert!(!pending.await.unwrap());
}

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

#[test]
fn attempt_change_and_terminal_clear_the_activity_description() {
    let registry = Arc::new(ToolActivityRegistry::default());
    let run = RunId::new();
    let subscription = registry.prepare(run).expect("new run observer");
    let next_attempt = AttemptId::FIRST.next().unwrap();
    let next_call = ToolCallId::new();
    let sequence_before_attempt = subscription.snapshot().sequence;
    let next = registry
        .begin(run, next_attempt, next_call, None)
        .expect("fallback attempt call");
    let reset = subscription.snapshot();
    assert_eq!(reset.attempt, next_attempt);
    assert_eq!(reset.phase, ToolActivityPhase::Active);
    assert_eq!(reset.active_call_count, 1);
    assert_eq!(
        reset.sequence,
        sequence_before_attempt + 2,
        "attempt change publishes Pending then Active"
    );

    drop(next);
    assert_eq!(subscription.snapshot().phase, ToolActivityPhase::Pending);
    let final_attempt = next_attempt.next().unwrap();
    registry.set_attempt(run, final_attempt);
    let transitioned = subscription.snapshot();
    assert_eq!(transitioned.attempt, final_attempt);
    assert_eq!(transitioned.phase, ToolActivityPhase::Pending);
    assert_eq!(transitioned.active_call_count, 0);
    registry.finish(run);
    let finished = subscription.snapshot();
    assert_eq!(finished.phase, ToolActivityPhase::Finished);
    assert_eq!(finished.active_call_count, 0);
    assert!(
        registry
            .begin(run, next_attempt, ToolCallId::new(), None)
            .is_none()
    );
}
