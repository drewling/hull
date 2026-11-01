use super::*;
use hull_runtime::{Runtime, Store};

fn test_controller() -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    HullConversationController,
) {
    let root = tempfile::tempdir().expect("isolated chat data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test Runtime executor starts");
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
        .expect("test Runtime starts");
    let controller = HullConversationController::new(runtime, executor.handle().clone());
    (root, executor, controller)
}

struct ConversationHost {
    view: Entity<HullConversationView>,
}

impl Render for ConversationHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

#[gpui::test]
fn pressing_return_to_send_does_not_require_a_tokio_timer_runtime(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (_root, _executor, controller) = test_controller();
    let (host, window) = test_cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| HullConversationView::new(controller, window, cx));
        view.update(cx, |view, _| {
            drop(view.load_task.take());
            view.history_load = HistoryLoad::Ready;
        });
        ConversationHost { view }
    });

    window.update(|window, cx| {
        let view = host.read(cx).view.clone();
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.set_value("hi", window, cx));
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();

    assert!(window.update(|_, cx| {
        let view = host.read(cx).view.read(cx);
        view.sending && view.turns.len() == 1 && view.turns[0].user_text == "hi"
    }));
}
