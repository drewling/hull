use super::*;
use gpui::{AppContext as _, Render};
use std::{cell::Cell, rc::Rc};

struct FooterHarness {
    opened: Rc<Cell<usize>>,
    toggled: Rc<Cell<usize>>,
}

impl Render for FooterHarness {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let opened = self.opened.clone();
        let toggled = self.toggled.clone();
        render(
            AwayFooterState {
                status: AwayFooterStatus::Present,
                busy: false,
                briefing: AwayBriefingState::Available,
            },
            move |_, _, _| toggled.set(toggled.get() + 1),
            move |_, _| opened.set(opened.get() + 1),
            cx,
        )
    }
}

#[gpui::test]
fn reopening_briefing_does_not_toggle_away(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.bind_keys(key_bindings()));
    let opened = Rc::new(Cell::new(0));
    let toggled = Rc::new(Cell::new(0));
    let (_view, window) = cx.add_window_view({
        let opened = opened.clone();
        let toggled = toggled.clone();
        move |window, cx| {
            let view = cx.new(|_| FooterHarness { opened, toggled });
            gpui_kit::base::Root::new(view, window, cx)
        }
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open latest Away briefing"))
            .expect("briefing control")
            .bounds()
    });
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
    assert_eq!(opened.get(), 1);
    assert_eq!(toggled.get(), 0);
    window.update(|window, cx| window.blur(cx));
    let mut focused = false;
    for _ in 0..4 {
        window.update(|window, cx| window.focus_next(cx));
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Open latest Away briefing")
                        && item.focused() == Some(true)
                })
        });
        if focused {
            break;
        }
    }
    assert!(focused, "briefing is keyboard reachable");
    window.simulate_keystrokes("enter");
    assert_eq!(opened.get(), 2, "Enter opens the briefing");
    window.simulate_keystrokes("space");
    assert_eq!(opened.get(), 3, "Space opens the briefing");
    assert_eq!(toggled.get(), 0);
}
