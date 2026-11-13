use super::{rail_item, seat_initials};
use crate::theme::SIDEBAR_RAIL_BUTTON;
use gpui::{
    AppContext as _, InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px,
};

struct RailItems;

impl Render for RailItems {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().flex().gap(px(8.)).children([
            observed_item("rail-test-chat", "Hull", false),
            observed_item("rail-test-inbox", "Inbox", false),
            observed_item("rail-test-seat", "Lead", false),
            observed_item("rail-test-settings", "Settings", false),
            observed_item("rail-test-away", "Away", true),
            observed_item("rail-test-briefing", "Briefing", false),
        ])
    }
}

fn observed_item(id: &'static str, label: &'static str, selected: bool) -> impl IntoElement {
    div().debug_selector(move || id.to_owned()).child(rail_item(
        id,
        label,
        selected,
        false,
        div().size(px(16.)),
    ))
}

#[gpui::test]
fn rail_destinations_share_equal_32_pixel_control_bounds(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_view, window) = cx.add_window_view(|window, cx| {
        let content = cx.new(|_| RailItems);
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(gpui::size(px(480.), px(240.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let first = window
        .debug_bounds("rail-test-chat")
        .expect("Hull rail box");
    assert_eq!(f32::from(first.size.width), SIDEBAR_RAIL_BUTTON);
    assert_eq!(f32::from(first.size.height), SIDEBAR_RAIL_BUTTON);
    for id in [
        "rail-test-inbox",
        "rail-test-seat",
        "rail-test-settings",
        "rail-test-away",
        "rail-test-briefing",
    ] {
        let bounds = window.debug_bounds(id).expect("rail destination box");
        assert_eq!(bounds.size, first.size, "{id} differs from Hull rail box");
    }
}

#[test]
fn rail_initials_stay_single_letters_until_two_seats_collide() {
    assert_eq!(
        seat_initials(&["Builder", "Reviewer", "Designer", "Researcher", "Lead"]),
        ["B", "Rv", "D", "Rs", "L"]
    );
    assert_eq!(seat_initials(&["Builder", "Lead"]), ["B", "L"]);
    assert_eq!(seat_initials(&["Research", "Reader"]), ["Rs", "Ra"]);
    assert_eq!(seat_initials(&["Reviewer", "Reviewer"]), ["Re", "Re"]);
    assert_eq!(seat_initials(&["", "Lead"]), ["?", "L"]);
}
