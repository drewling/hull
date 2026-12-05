use gpui::AppContext;
use tokio_util::sync::CancellationToken;

#[gpui::test]
async fn dismissing_picker_cancels_provider_model_discovery(test_cx: &mut gpui::TestAppContext) {
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let cancellation = CancellationToken::new();
    struct Harness;
    impl gpui::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }
    let (_, window) = test_cx.add_window_view(|_, _| Harness);
    window.update(|_, cx| {
        let picker = cx.new(|_| {
            let model_data =
                crate::runtime_data::RuntimeModelData::new(data.host_data(), Some(data.project()));
            let mut picker = super::ModelPicker::new(model_data);
            picker.open = true;
            picker.discovery_cancellation = Some(cancellation.clone());
            picker
        });
        picker.update(cx, |picker, cx| picker.set_open(false, cx));
    });
    assert!(cancellation.is_cancelled());
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
