use super::{
    SIDEBAR_RAIL_AVATAR_SIZE, SIDEBAR_RAIL_BUTTON, rail_item, seat_avatar, seat_rail_labels,
    seat_symbol_collision_ordinals,
};
use gpui::{
    AppContext as _, InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px,
};
use hull_core::{
    ExecutionState, LastActivity, ProjectId, SeatAttention, SeatId, UsageSubject, UsageTotals,
    ViewError,
};
use uuid::Uuid;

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

struct CollisionAvatars {
    seats: Vec<hull_core::SeatView>,
}

impl Render for CollisionAvatars {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let ordinals = seat_symbol_collision_ordinals(&self.seats);
        div()
            .flex()
            .flex_col()
            .children(self.seats.iter().map(|seat| {
                let seat_id = seat.seat;
                div()
                    .w(px(crate::sidebar::SIDEBAR_RAIL_WIDTH))
                    .h(px(SIDEBAR_RAIL_BUTTON))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(rail_item(
                        format!("collision-seat-rail-{seat_id}"),
                        seat.display_name.clone(),
                        false,
                        false,
                        seat_avatar(
                            seat,
                            SIDEBAR_RAIL_AVATAR_SIZE,
                            ordinals.get(&seat_id).copied(),
                            cx,
                        ),
                    ))
                    .into_any_element()
            }))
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

fn bounds_overlap(first: &gpui::Bounds<gpui::Pixels>, second: &gpui::Bounds<gpui::Pixels>) -> bool {
    let first_left = f32::from(first.origin.x);
    let first_top = f32::from(first.origin.y);
    let first_right = first_left + f32::from(first.size.width);
    let first_bottom = first_top + f32::from(first.size.height);
    let second_left = f32::from(second.origin.x);
    let second_top = f32::from(second.origin.y);
    let second_right = second_left + f32::from(second.size.width);
    let second_bottom = second_top + f32::from(second.size.height);

    first_left < second_right
        && second_left < first_right
        && first_top < second_bottom
        && second_top < first_bottom
}

fn seat_id_with_bits(high: u64, low: u64) -> SeatId {
    SeatId::from_uuid(Uuid::from_u128((u128::from(high) << 64) | u128::from(low)))
}

fn synthetic_seat_view(
    project: ProjectId,
    seat: SeatId,
    display_name: &str,
) -> hull_core::SeatView {
    hull_core::SeatView {
        project,
        seat,
        pod: Err(ViewError::Unknown),
        display_name: display_name.to_owned(),
        execution: ExecutionState::Idle,
        attention: SeatAttention::None,
        current_task: Ok(None),
        current_run: Ok(None),
        route_label: Err(ViewError::Unknown),
        last_activity: LastActivity::Unknown,
        usage: UsageTotals::empty(UsageSubject::Seat(seat)),
    }
}

#[test]
fn collision_ordinals_are_only_for_matching_loaded_symbol_and_tone_pairs() {
    let project = ProjectId::new();
    let first = synthetic_seat_view(project, seat_id_with_bits(7, 1), "Lead");
    let same_symbol_other_tone = synthetic_seat_view(project, seat_id_with_bits(8, 65), "Designer");
    let different_symbol = synthetic_seat_view(project, seat_id_with_bits(9, 2), "Builder");
    let ordinals = seat_symbol_collision_ordinals(&[
        first.clone(),
        same_symbol_other_tone.clone(),
        different_symbol.clone(),
    ]);

    assert!(
        ordinals.is_empty(),
        "unique symbol-and-tone pairs have no badge"
    );
}

#[test]
fn collision_ordinals_follow_seat_id_order_not_input_order() {
    let project = ProjectId::new();
    let first = synthetic_seat_view(project, seat_id_with_bits(7, 1), "Lead");
    let second = synthetic_seat_view(project, seat_id_with_bits(99, 321), "Builder");
    let different_symbol = synthetic_seat_view(project, seat_id_with_bits(4, 2), "Designer");
    let ordinals =
        seat_symbol_collision_ordinals(&[second.clone(), different_symbol.clone(), first.clone()]);

    assert_eq!(ordinals.get(&first.seat), Some(&1));
    assert_eq!(ordinals.get(&second.seat), Some(&2));
    assert!(!ordinals.contains_key(&different_symbol.seat));
}

#[test]
fn adding_an_earlier_loaded_collision_shifts_list_local_ordinals() {
    let project = ProjectId::new();
    let first = synthetic_seat_view(project, seat_id_with_bits(7, 1), "Lead");
    let second = synthetic_seat_view(project, seat_id_with_bits(99, 321), "Builder");
    let before = seat_symbol_collision_ordinals(&[second.clone(), first.clone()]);
    assert_eq!(before.get(&first.seat), Some(&1));

    let earlier = synthetic_seat_view(project, seat_id_with_bits(1, 641), "Reviewer");
    let after = seat_symbol_collision_ordinals(&[second.clone(), first.clone(), earlier.clone()]);

    assert_eq!(after.get(&earlier.seat), Some(&1));
    assert_eq!(after.get(&first.seat), Some(&2));
    assert_eq!(after.get(&second.seat), Some(&3));
}

#[test]
fn collision_ordinals_leave_tooltip_and_accessible_name_unchanged() {
    let project = ProjectId::new();
    let first = synthetic_seat_view(project, seat_id_with_bits(7, 1), "Lead");
    let second = synthetic_seat_view(project, seat_id_with_bits(99, 321), "Builder");
    let original_labels = seat_rail_labels(&first);
    let ordinals = seat_symbol_collision_ordinals(&[first.clone(), second]);

    assert_eq!(ordinals.get(&first.seat), Some(&1));
    assert_eq!(
        original_labels,
        ("Lead, idle status".to_owned(), "Lead".to_owned())
    );
    assert_eq!(seat_rail_labels(&first), original_labels);
}

#[gpui::test]
fn collision_badges_do_not_cover_symbols_or_running_dots(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let project = ProjectId::new();
    let mut first = synthetic_seat_view(project, seat_id_with_bits(7, 1), "Lead");
    let mut second = synthetic_seat_view(project, seat_id_with_bits(99, 321), "Builder");
    first.execution = ExecutionState::Running;
    second.execution = ExecutionState::Running;
    let seats = vec![first.clone(), second.clone()];
    let (_view, window) = cx.add_window_view(move |window, cx| {
        let content = cx.new(|_| CollisionAvatars { seats });
        gpui_kit::base::Root::new(content, window, cx)
    });
    window.simulate_resize(gpui::size(px(crate::sidebar::SIDEBAR_RAIL_WIDTH), px(72.)));
    window.update(|window, cx| window.draw(cx).clear(cx));

    for (symbol_selector, badge_selector, running_dot_selector) in [
        (
            "seat-avatar-symbol-1",
            "seat-avatar-badge-1",
            "seat-avatar-running-dot-1",
        ),
        (
            "seat-avatar-symbol-2",
            "seat-avatar-badge-2",
            "seat-avatar-running-dot-2",
        ),
    ] {
        let symbol = window
            .debug_bounds(symbol_selector)
            .expect("seat symbol bounds");
        let badge = window
            .debug_bounds(badge_selector)
            .expect("collision badge bounds");
        let running_dot = window
            .debug_bounds(running_dot_selector)
            .expect("running dot bounds");

        assert!(
            !bounds_overlap(&badge, &symbol),
            "badge covers symbol: {badge_selector}"
        );
        assert!(
            !bounds_overlap(&badge, &running_dot),
            "badge covers running dot: {badge_selector}"
        );
    }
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
