use super::*;

fn offered_models_server() -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; 2048];
        let _ = socket.read(&mut request).unwrap();
        let body = r#"{"data":[{"id":"offered-model"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        socket.flush().unwrap();
    });
    (endpoint, server)
}

fn mount_catalog_view(
    test_cx: &mut gpui::TestAppContext,
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat_view: hull_core::SeatView,
) -> (Entity<SeatView>, &mut gpui::VisualTestContext) {
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    (view, window)
}

fn catalog_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    base: &str,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let document = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"base-provider","provider":"openai","endpoint":"https://api.openai.com/v1","model":base}]});
    std::fs::write(
        root.join("provider-routes.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root).unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Catalog".into(),
            root.to_path_buf(),
        ))
        .unwrap();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "worker".into(),
        ))
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Catalog",
        root.to_path_buf(),
    );
    (
        runtime,
        data,
        SeatViewTarget {
            project: Some(project),
            seat,
        },
        seat_view,
    )
}

async fn click_catalog_candidate(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    candidate: &str,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu chip");
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(picker, |picker, _| {
            picker.open
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == candidate && choice.disabled_reason.is_none())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot.label().is_some_and(|label| {
                    label.starts_with(candidate) && label.contains("Offered by")
                })
            })
            .expect("provider-discovered model row");
    });
    window.simulate_keystrokes("down down enter");
}

fn assert_model_chip_focused(window: &mut gpui::VisualTestContext, view: &Entity<SeatView>) {
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window),
            "model chip regains focus after selection; editor={}, menu_open={}",
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            view.read(cx).model_picker.as_ref().unwrap().read(cx).open,
        );
    });
}

fn assert_signed_out_providers(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for label in ["Connect OpenAI", "Connect Anthropic"] {
            assert!(
                snapshots
                    .iter()
                    .any(|snapshot| snapshot.label().is_some_and(|text| text.starts_with(label))),
                "missing {label}"
            );
        }
    });
}

async fn assert_reopens_by_keyboard(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<SeatView>,
    picker: &gpui::Entity<crate::model_picker::ModelPicker>,
) {
    window.simulate_keystrokes("enter");
    window
        .condition(picker, |picker, _| picker.open && !picker.is_loading())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.dispatch_action(gpui_kit::base::actions::Cancel);
    assert_model_chip_focused(window, view);
    window.simulate_keystrokes("space");
    window.condition(picker, |picker, _| picker.open).await;
}

#[gpui::test]
async fn dismissing_model_menu_during_selection_load_does_not_leave_a_discovery_notice(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, "base-model");
    let (view, window) = mount_catalog_view(test_cx, data, target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;

    let (started_sender, started_receiver) = std::sync::mpsc::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let blocked_worker = executor.spawn_blocking(move || {
        started_sender.send(()).unwrap();
        release_receiver.recv().unwrap();
    });
    started_receiver.recv().unwrap();

    let trigger = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu trigger");
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| picker.open && picker.is_loading())
        .await;
    window.update(|_, cx| picker.update(cx, |picker, cx| picker.set_open(false, cx)));
    window.condition(&picker, |picker, _| !picker.open).await;
    assert!(window.update(|_, cx| picker.read(cx).is_loading()));

    release_sender.send(()).unwrap();
    executor.block_on(blocked_worker).unwrap();
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let picker = picker.read(cx);
        let checking = crate::model_picker::MODEL_DISCOVERY_CHECKING;
        assert_ne!(picker.notice(Some("Builder")).as_deref(), Some(checking));
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label().is_some_and(|label| label == checking)),
            "dismissed model discovery must not leave its checking notice in the composer"
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn signed_out_model_menu_offers_both_providers_and_restores_chip_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let base = hull_runtime::catalog_models("openai").first().unwrap().id;
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    std::fs::remove_file(root.path().join("provider-routes.json")).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading()
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == "Connect OpenAI")
        })
        .await;
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model chip");
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| picker.open && !picker.is_loading())
        .await;
    assert_signed_out_providers(window);
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert_model_chip_focused(window, &view);
    assert_reopens_by_keyboard(window, &view, &picker).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn assert_model_load_error(
    window: &mut gpui::VisualTestContext,
    picker: &gpui::Entity<crate::model_picker::ModelPicker>,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            picker.read(cx).menu_status().is_none(),
            "error is not repeated in popup status"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.label().is_some_and(|label| {
                        label.starts_with("Couldn't load saved selection. Retry")
                    })
                })
        );
    });
    assert!(
        window
            .debug_bounds("model-choice-disabled-reason")
            .is_none(),
        "load error is not repeated below choices"
    );
}

#[gpui::test]
async fn model_menu_shows_retry_when_selection_cannot_load(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let base = hull_runtime::catalog_models("openai").first().unwrap().id;
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open && picker.error.is_some() && !picker.is_loading()
        })
        .await;
    assert_model_load_error(window, &picker);
    let retry = window
        .debug_bounds("model-selection-retry")
        .expect("retry button");
    window.simulate_click(retry.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open && picker.error.is_some() && !picker.is_loading()
        })
        .await;
}

#[gpui::test]
async fn selecting_provider_discovered_model_saves_it_for_the_seat(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = offered_models_server();
    let base = "base-model";
    let candidate = "offered-model";
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "base",
            "routes": [{
                "id": "base",
                "provider_id": "fixture",
                "provider": "chat_completions",
                "endpoint": endpoint,
                "model": base
            }]
        })
        .to_string(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (view, window) = mount_catalog_view(test_cx, data, target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    click_catalog_candidate(window, &picker, candidate).await;
    window
        .condition(&picker, |picker, _| picker.label() == candidate)
        .await;
    assert_model_chip_focused(window, &view);
    assert_reopens_by_keyboard(window, &view, &picker).await;
    let selection = executor
        .block_on(runtime.seat_model_selection(target.project.unwrap(), target.seat))
        .unwrap();
    assert!(
        matches!(selection.current_route, hull_runtime::SeatModelRouteStatus::Configured { ref model, .. } if model == candidate)
    );
    server.join().unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
