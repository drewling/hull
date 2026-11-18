use super::*;
use futures_util::FutureExt as _;
use gpui::Modifiers;
use std::{panic::AssertUnwindSafe, sync::Arc, time::Duration};

fn schedule_view_fixture<'a>(
    test_cx: &'a mut gpui::TestAppContext,
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    provider: Arc<ScriptedProvider>,
) -> (
    Runtime,
    Entity<SeatView>,
    SeatViewTarget,
    &'a mut gpui::VisualTestContext,
) {
    let (runtime, data, worker_target, _, _) =
        catalog::scripted_model_fixture(root, executor, provider);
    let project = worker_target.project.expect("fixture project");
    let lead = executor
        .block_on(runtime.ensure_default_project_lead(project))
        .unwrap()
        .designation
        .seat
        .expect("designated lead");
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == lead)
        .expect("lead seat view");
    let target = SeatViewTarget {
        project: Some(project),
        seat: lead,
    };
    let (view, window) = catalog::mount_catalog_view(test_cx, data, target, seat);
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.set_project_lead(Some(true), cx));
        window.draw(cx).clear(cx);
    });
    (runtime, view, target, window)
}

fn assert_provider_received_full_routine_prompt(provider: &ScriptedProvider) {
    provider.requests(|requests| {
        let message = requests
            .first()
            .expect("one provider request")
            .messages
            .iter()
            .find(|message| message.role() == hull_core::Role::User)
            .expect("user prompt");
        let text = message
            .content()
            .iter()
            .filter_map(|block| match block {
                hull_core::ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("The user selected Routine intent."));
        assert!(text.contains("Never guess missing or ambiguous schedule details."));
        assert!(text.contains("Review support tickets monthly"));
        assert!(!text.contains("Schedule request:"));
    });
}

/// Names the wait that timed out and the state around Send, because the three waits look alike in CI.
fn report_phase_timeout(
    outcome: std::thread::Result<()>,
    phase: &str,
    view: &Entity<SeatView>,
    window: &mut gpui::VisualTestContext,
    provider: &ScriptedProvider,
) {
    let Err(panic) = outcome else { return };
    let state = window.update(|window, cx| {
        let send = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Send message"))
            .map(|item| (item.bounds(), item.disabled()));
        let view = view.read(cx);
        format!(
            "requests={}, composer_sending={}, editor_nonempty={}, send={send:?}",
            provider.request_count(),
            view.composer_sending,
            !view.editor.read(cx).value().is_empty(),
        )
    });
    eprintln!("schedule prompt timed out waiting for: {phase}; {state}");
    std::panic::resume_unwind(panic);
}

async fn send_schedule_request(
    view: &Entity<SeatView>,
    window: &mut gpui::VisualTestContext,
    provider: &ScriptedProvider,
) {
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    let loaded = AssertUnwindSafe(window.condition(&picker, |picker, _| !picker.is_loading()))
        .catch_unwind()
        .await;
    report_phase_timeout(loaded, "model picker loaded", view, window, provider);
    let schedule = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Schedule"))
            .expect("Schedule composer control")
            .bounds()
    });
    window.simulate_click(schedule.center(), Modifiers::default());
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Review support tickets monthly");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window.debug_bounds("seat-chat.send").expect("Send control");
    window.simulate_click(send.center(), Modifiers::default());
    let requested = AssertUnwindSafe(window.condition(view, |_, _| provider.request_count() == 1))
        .catch_unwind()
        .await;
    report_phase_timeout(
        requested,
        "provider received the request",
        view,
        window,
        provider,
    );
    let settled = AssertUnwindSafe(window.condition(view, |view, _| !view.composer_sending))
        .catch_unwind()
        .await;
    report_phase_timeout(settled, "composer stopped sending", view, window, provider);
    wait_for_completed_turn(view, window).await;
}

async fn wait_for_completed_turn(view: &Entity<SeatView>, window: &mut gpui::VisualTestContext) {
    let test_cx = window.cx.clone();
    let completed = view.condition::<super::SeatViewEvent>(&test_cx, |view, _| {
        matches!(view.current_run, Ok(None))
    });
    let timeout = window.executor().timer(Duration::from_secs(5));
    let completed = matches!(
        futures_util::future::select(Box::pin(completed), Box::pin(timeout)).await,
        futures_util::future::Either::Left(((), _))
    );
    assert!(
        completed,
        "scheduled turn did not finish; visible transcript labels: {:?}",
        visible_transcript_labels(window)
    );
}

async fn wait_for_transcript_prompt_row(
    view: &Entity<SeatView>,
    window: &mut gpui::VisualTestContext,
    expected_display_text: &str,
) {
    let test_cx = window.cx.clone();
    let transcript = window.update(|_, cx| view.read(cx).transcript.clone());
    let has_prompt =
        transcript.condition::<crate::transcript::TranscriptEvent>(&test_cx, |transcript, _| {
            crate::transcript::tests::has_user_prompt_display_text(
                transcript,
                expected_display_text,
            )
        });
    let timeout = window.executor().timer(Duration::from_secs(5));
    let rendered = matches!(
        futures_util::future::select(Box::pin(has_prompt), Box::pin(timeout)).await,
        futures_util::future::Either::Left(((), _))
    );
    assert!(
        rendered,
        "transcript prompt did not render within 5s; expected {expected_display_text:?}; labels: {:?}",
        visible_transcript_labels(window)
    );
}

fn visible_transcript_labels(window: &mut gpui::VisualTestContext) -> Vec<String> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect()
    })
}

async fn assert_transcript_prompt(
    runtime: &Runtime,
    executor: &tokio::runtime::Runtime,
    target: SeatViewTarget,
    view: &Entity<SeatView>,
    window: &mut gpui::VisualTestContext,
) {
    wait_for_transcript_prompt_row(
        view,
        window,
        "Schedule request: Review support tickets monthly",
    )
    .await;
    let project = target.project.expect("project lead target");
    let runs = executor
        .block_on(runtime.seat_transcript_runs(Some(project), target.seat))
        .unwrap();
    let prompt = runs
        .first()
        .and_then(|run| run.user_messages.first())
        .expect("routine prompt in transcript history");
    assert_eq!(
        prompt.display_text(),
        Some("Schedule request: Review support tickets monthly")
    );
    let content = prompt
        .content()
        .iter()
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(content.contains("The user selected Routine intent."));
    let labels = visible_transcript_labels(window);
    assert!(
        labels
            .iter()
            .any(|label| label.contains("Copy message") && label.contains("from You")),
        "visible transcript labels: {labels:?}"
    );
}

#[gpui::test]
async fn schedule_prompt_is_labeled_without_changing_provider_content(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "What time should it run?",
    )]));
    let (runtime, view, target, window) =
        schedule_view_fixture(test_cx, root.path(), &executor, provider.clone());
    send_schedule_request(&view, window, &provider).await;
    assert_provider_received_full_routine_prompt(&provider);
    assert_transcript_prompt(&runtime, &executor, target, &view, window).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
