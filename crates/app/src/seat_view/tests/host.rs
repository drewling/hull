use super::*;

struct EmptyHostHarness;

impl Render for EmptyHostHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn host_view_rejects_project_scoped_and_unmatched_targets(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "Fixture",
    );
    let _ = test_cx.add_window_view(|window, cx| {
        for target in [
            SeatViewTarget {
                project: None,
                seat: hull_core::SeatId::new(),
            },
            SeatViewTarget {
                project: Some(hull_core::ProjectId::new()),
                seat: hull_core::SeatId::HULL_LEAD,
            },
        ] {
            assert!(SeatView::new(data.host_data(), target, None, window, cx).is_err());
        }
        EmptyHostHarness
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
