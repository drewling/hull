use super::*;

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
        .condition(picker, |picker, _| picker.open && !picker.is_loading())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot.label().is_some_and(|label| {
                    label.starts_with(candidate) && label.contains("Availability not checked")
                })
            })
            .expect("unverified catalog model row");
    });
    window.simulate_keystrokes("down down enter");
}

fn assert_model_chip_focused(window: &mut gpui::VisualTestContext, view: &Entity<SeatView>) {
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus_handles()
                .model
                .is_focused(window),
            "model chip regains focus after selection"
        );
    });
}

#[gpui::test]
async fn selecting_catalog_model_saves_it_for_the_seat(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let models = hull_runtime::catalog_models("openai");
    let base = models.first().unwrap().id;
    let candidate = models.get(1).unwrap().id;
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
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
        .condition(&picker, |picker, _| {
            !picker.is_loading()
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == candidate && choice.disabled_reason.is_none())
        })
        .await;
    click_catalog_candidate(window, &picker, candidate).await;
    window
        .condition(&picker, |picker, _| picker.label() == candidate)
        .await;
    assert_model_chip_focused(window, &view);
    let selection = executor
        .block_on(runtime.seat_model_selection(target.project.unwrap(), target.seat))
        .unwrap();
    assert!(
        matches!(selection.current_route, hull_runtime::SeatModelRouteStatus::Configured { ref model, .. } if model == candidate)
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
