use super::{Notice, ToastWindowExt as _};
use gpui::{AppContext as _, Context, Render, Window, div, prelude::*, px, size};

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full()
    }
}

#[gpui::test]
fn bottom_notice_stays_inside_window_on_entry_and_after_settling(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| Empty);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(size(px(1280.), px(800.)));
    window.update(|window, cx| {
        window.push_toast(
            Notice::error().content(|| {
                div()
                    .debug_selector(|| "bottom-notice-content".into())
                    .h(px(80.))
                    .child("Some sources couldn't load")
                    .into_any_element()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let first = window
        .debug_bounds("bottom-notice-content")
        .expect("notice content");
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let settled = window
        .debug_bounds("bottom-notice-content")
        .expect("settled notice content");
    let viewport = window.update(|window, _| window.viewport_size());
    assert!(
        first.bottom() <= viewport.height && settled.bottom() <= viewport.height,
        "first bottom {:?}, settled bottom {:?}, viewport {:?}",
        first.bottom(),
        settled.bottom(),
        viewport.height
    );
}
