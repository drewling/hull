use super::*;

struct BottomAnchoredComposer(Entity<ModelMenuHarness>);

impl Render for BottomAnchoredComposer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

#[gpui::test]
fn clearing_loading_status_during_a_press_keeps_the_same_send_target(cx: &mut TestAppContext) {
    send_during_loading_transition(cx, Transition::ClearDuring);
}

#[gpui::test]
fn showing_loading_status_during_a_press_keeps_the_same_send_target(cx: &mut TestAppContext) {
    send_during_loading_transition(cx, Transition::ShowDuring);
}

#[gpui::test]
fn clearing_loading_status_before_a_press_preserves_the_observed_send_target(
    cx: &mut TestAppContext,
) {
    send_during_loading_transition(cx, Transition::ClearBefore);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transition {
    ClearDuring,
    ShowDuring,
    ClearBefore,
}

fn press_down(window: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    window.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
}

fn send_during_loading_transition(cx: &mut TestAppContext, transition: Transition) {
    cx.update(crate::theme::init_test_app);
    let (frame, window) = cx.add_window_view(|window, cx| {
        let composer = cx.new(|cx| fixture(window, cx));
        BottomAnchoredComposer(composer)
    });
    let view = window.update(|_, cx| frame.read(cx).0.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.props.notice = (transition != Transition::ShowDuring)
                .then(|| crate::model_picker::LOADING_MODEL_STATUS.to_owned());
            let editor = view.composer.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_value("A deliberate message".to_owned(), window, cx)
            });
            cx.notify();
        })
    });
    let target = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Send"))
            .expect("send target")
            .bounds()
            .center()
    });
    if transition != Transition::ClearBefore {
        press_down(window, target);
    }
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.props.notice = (transition == Transition::ShowDuring)
                .then(|| crate::model_picker::LOADING_MODEL_STATUS.to_owned());
            cx.notify();
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    if transition == Transition::ClearBefore {
        press_down(window, target);
    }
    window.simulate_event(gpui::MouseUpEvent {
        position: target,
        button: gpui::MouseButton::Left,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).sends,
            1,
            "the original mouse press should send exactly once"
        )
    });
}
