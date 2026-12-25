use std::sync::Arc;
use std::time::Duration;

use hull_core::{ProjectId, SeatId, Timestamp};
use hull_runtime::{
    AnswerDecisionInput, HostProviderRouteSettings, ProfileUpdate, Runtime, ShutdownMode,
    testing::{ScriptedProvider, create_question, text_turn},
};
use hull_store::Store;
use tokio::sync::Notify;
fn seed_profile_questions(root: &std::path::Path, count: usize) -> Vec<AnswerDecisionInput> {
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Profile", &root.canonicalize().unwrap())
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    (0..count)
        .map(|_| create_question(&store, project, seat).unwrap())
        .collect()
}

struct SchedulerFixture {
    root: tempfile::TempDir,
    answers: Vec<AnswerDecisionInput>,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    started: Arc<Notify>,
    release: Arc<Notify>,
}

async fn scheduler_fixture() -> SchedulerFixture {
    let root = tempfile::tempdir().unwrap();
    let answers = seed_profile_questions(root.path(), 16);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("Favors reversible changes"),
            text_turn("New profile"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let (runtime, route) =
        super::user_profile::profile_runtime(root.path(), provider.clone()).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(route),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime.start_routine_scheduler(None).unwrap();
    SchedulerFixture {
        root,
        answers,
        runtime,
        provider,
        started,
        release,
    }
}

async fn submit_answers(fixture: &SchedulerFixture, offset: usize) {
    for answer in fixture.answers.iter().skip(offset).take(8) {
        fixture
            .runtime
            .answer_decision(answer.clone())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn scheduled_profile_rewrite_publishes_and_survives_reopen() {
    let fixture = scheduler_fixture().await;
    submit_answers(&fixture, 0).await;
    tokio::time::timeout(Duration::from_secs(5), fixture.started.notified())
        .await
        .unwrap();
    assert_eq!(fixture.provider.request_count(), 1);
    fixture.provider.requests(|requests| {
        assert!(requests[0].tools.is_empty());
        assert_eq!(requests[0].max_output_tokens, Some(2048));
        let evidence = requests[0]
            .messages
            .iter()
            .flat_map(|message| message.content())
            .find_map(|block| match block {
                hull_core::ContentBlock::Text { text } if text.starts_with('{') => Some(text),
                _ => None,
            })
            .expect("rewrite includes evidence data");
        let evidence: serde_json::Value = serde_json::from_str(evidence).unwrap();
        assert_eq!(evidence["evidence"].as_array().unwrap().len(), 8);
    });
    let mut changes = fixture.runtime.subscribe_changes();
    fixture.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            changes.recv().await.unwrap();
            if fixture.runtime.user_profile().await.unwrap().text == "Favors reversible changes" {
                break;
            }
        }
    })
    .await
    .expect("scheduled profile was published");
    let profile = fixture.runtime.user_profile().await.unwrap();
    assert_eq!(profile.new_evidence_count, 0);
    assert!(!profile.rewrite_required);
    assert_eq!(fixture.provider.request_count(), 1);
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(fixture.runtime);
    let reopened = Runtime::open_local(fixture.root.path()).await.unwrap();
    assert_eq!(
        reopened.user_profile().await.unwrap().text,
        "Favors reversible changes"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn reset_during_scheduled_rewrite_cannot_publish_stale_profile() {
    let fixture = scheduler_fixture().await;
    submit_answers(&fixture, 0).await;
    tokio::time::timeout(Duration::from_secs(5), fixture.started.notified())
        .await
        .unwrap();
    let snapshot = fixture.runtime.user_profile().await.unwrap();
    fixture
        .runtime
        .reset_user_profile(snapshot.revision)
        .await
        .unwrap();
    submit_answers(&fixture, 8).await;
    let next_rewrite = fixture.started.notified();
    fixture.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), next_rewrite)
        .await
        .expect("scheduler processed the stale response and started the new rewrite");
    let after_reset = fixture.runtime.user_profile().await.unwrap();
    assert!(after_reset.text.is_empty());
    assert_eq!(after_reset.new_evidence_count, 8);
    assert_eq!(fixture.provider.request_count(), 2);
    fixture
        .runtime
        .shutdown(ShutdownMode::CancelActive)
        .await
        .unwrap();
}

pub(super) fn seed_profile(
    store: &Store,
    root: &std::path::Path,
    text: &str,
) -> (ProjectId, SeatId, hull_core::EventId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Profile fixture", root)
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(store, project, seat).unwrap())
        .unwrap();
    let snapshot = store.user_profile().unwrap();
    let evidence = snapshot.evidence[0].id;
    store
        .commit_profile_rewrite(snapshot.revision, text)
        .unwrap();
    (project, seat, evidence)
}

#[tokio::test]
async fn stalled_profile_does_not_delay_due_routine() {
    let fixture = scheduler_fixture().await;
    submit_answers(&fixture, 0).await;
    tokio::time::timeout(Duration::from_secs(5), fixture.started.notified())
        .await
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let project_root = fixture.root.path().join("scheduled");
    std::fs::create_dir(&project_root).unwrap();
    fixture
        .runtime
        .create_project(project, "Scheduled work".into(), project_root)
        .await
        .unwrap();
    fixture
        .runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let mut changes = fixture.runtime.subscribe_changes();
    let routine = super::routine_work_acceptance::create_one_off(
        &fixture.runtime,
        project,
        seat,
        Timestamp::now(),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if fixture
                .runtime
                .routine(project, routine)
                .await
                .unwrap()
                .unwrap()
                .has_scheduled_occurrence
            {
                break;
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .expect("routine started while profile provider is stalled");
    assert_eq!(fixture.provider.request_count(), 1);
    fixture
        .runtime
        .shutdown(ShutdownMode::CancelActive)
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelled_settings_rewrite_waiting_on_automatic_rewrite_never_starts_a_second_call() {
    let fixture = scheduler_fixture().await;
    submit_answers(&fixture, 0).await;
    tokio::time::timeout(Duration::from_secs(5), fixture.started.notified())
        .await
        .unwrap();
    let cancellation = tokio_util::sync::CancellationToken::new();
    let waiting_cancellation = cancellation.clone();
    let runtime = fixture.runtime.clone();
    let waiting = tokio::spawn(async move {
        runtime
            .update_user_profile(
                Some(hull_runtime::RouteId::from("profile")),
                ProfileUpdate::WhenStale,
                waiting_cancellation,
            )
            .await
    });
    tokio::task::yield_now().await;
    cancellation.cancel();
    fixture.release.notify_one();
    assert!(waiting.await.unwrap().is_err());
    assert_eq!(fixture.provider.request_count(), 1);
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn settings_rewrite_waiting_on_automatic_rewrite_rechecks_the_new_revision() {
    let fixture = scheduler_fixture().await;
    submit_answers(&fixture, 0).await;
    tokio::time::timeout(Duration::from_secs(5), fixture.started.notified())
        .await
        .unwrap();
    let runtime = fixture.runtime.clone();
    let settings = tokio::spawn(async move {
        runtime
            .update_user_profile(
                Some(hull_runtime::RouteId::from("profile")),
                ProfileUpdate::WhenDue,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    tokio::task::yield_now().await;
    fixture.release.notify_one();
    settings.await.unwrap().unwrap();
    assert_eq!(fixture.provider.request_count(), 1);
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
