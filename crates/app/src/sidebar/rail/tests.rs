use super::{SIDEBAR_RAIL_BUTTON, rail_item, seat_rail_labels};
use gpui::{
    AppContext as _, InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px,
};

#[test]
fn rail_tooltip_distinguishes_stale_and_unknown_seats() {
    use hull_core::{AttentionReason, SeatAttention};
    let mut seat = crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated)
        .seats
        .into_iter()
        .find(|seat| {
            seat.attention
                == SeatAttention::NeedsAttention {
                    reason: AttentionReason::Stale,
                }
        })
        .expect("stale seat");
    seat.display_name = "Reviewer".into();
    let (accessible, tooltip) = seat_rail_labels(&seat);
    assert_eq!(accessible, "Reviewer, stale status");
    assert_eq!(tooltip, "Reviewer · Stale");
    seat.attention = SeatAttention::Unknown;
    let (accessible, tooltip) = seat_rail_labels(&seat);
    assert_eq!(accessible, "Reviewer, unknown status");
    assert_eq!(tooltip, "Reviewer · Unknown");
}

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
