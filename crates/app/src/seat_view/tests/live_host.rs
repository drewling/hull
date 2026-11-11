use super::*;
use hull_core::{CommandId, ContentBlock, Message, MessageId, Role, SeatId};
use hull_runtime::{
    DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution,
    testing::{ScriptedProvider, text_turn},
};
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises external admission and completion on the same mounted host view"
)]
async fn hidden_project_free_hull_reply_preserves_unsent_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("automatic reply")])
            .with_gate(started.clone(), release.clone()),
    );
    let route = RouteId::from("host-route");
    let provider_id = ProviderId::from("scripted");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider,
        }],
    )
    .unwrap();
    assert!(
        executor
            .block_on(runtime.list_projects(0, 10))
            .unwrap()
            .projects
            .is_empty()
    );
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
        directory.path().to_owned(),
    );
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let preferences = directory.path().join("preferences.json");
    let (view, window) = test_cx.add_window_view(|window, cx| {
        SeatView::new_with_draft_preferences_path(
            data.host_data(),
            target,
            None,
            preferences.clone(),
            window,
            cx,
        )
    });
    window.simulate_input("unsent draft");
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("unsent draft")
    );
    window.update(|_, cx| view.update(cx, |view, cx| view.set_active(false, cx)));
    let run = RunId::new();
    let sending_runtime = runtime.clone();
    let send = executor.spawn(async move {
        sending_runtime
            .send_to_seat(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: SeatId::HULL_LEAD,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "external message".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route,
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("route.toml").unwrap(),
                        ContentHash::sha256(b"route"),
                    ),
                    max_output_tokens: None,
                },
            })
            .await
    });
    window
        .condition(&view, |view, _| view.stream_run == Some(run))
        .await;
    executor
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), started.notified()).await })
        .unwrap();
    release.notify_one();
    window
        .condition(&view, |view, _| {
            view.has_unread() && view.stream_run.is_none()
        })
        .await;
    assert!(matches!(
        executor.block_on(async { tokio::time::timeout(Duration::from_secs(5), send).await }).unwrap().unwrap().unwrap(),
        SeatMessageDelivery::Submitted { run: completed } if completed == run
    ));
    assert_eq!(
        executor
            .block_on(runtime.run_record(None, run))
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "unsent draft");
            assert!(view.has_unread());
            view.set_active(true, cx);
            assert!(!view.has_unread());
            assert_eq!(view.editor.read(cx).value(), "unsent draft");
        });
    });
    assert_eq!(
        crate::voice_preferences::load_seat_composer_draft(
            &preferences,
            Some(directory.path()),
            None,
            target.seat,
        )
        .unwrap()
        .as_deref(),
        Some("unsent draft")
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
