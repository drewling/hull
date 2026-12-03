use super::{
    Frequency, FrequencyChange, RoutinePagingState, one_off_schedule, parse_clock,
    recurring_schedule, run_now_blocked_reason,
};
use hull_core::{Recurrence, Timestamp};

#[test]
fn new_recurring_schedule_uses_detected_zone_without_changing_saved_zone() {
    const CHILD: &str = "HULL_ROUTINE_ZONE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "routines_view::tests::new_recurring_schedule_uses_detected_zone_without_changing_saved_zone",
            ])
            .env(CHILD, "1")
            .env("TZ", "America/Los_Angeles")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert_eq!(
        jiff::tz::TimeZone::system().iana_name(),
        Some("America/Los_Angeles")
    );
    let created =
        recurring_schedule(None, Frequency::Daily, FrequencyChange::Unchanged, 9, 0).unwrap();
    assert!(
        matches!(created, Recurrence::Daily { ref zone, .. } if zone.name() == "America/Los_Angeles")
    );
    let saved = Recurrence::Daily {
        at_local: jiff::civil::time(9, 0, 0, 0),
        zone: hull_core::ValidatedZone::parse("Etc/UTC").unwrap(),
    };
    let edited = recurring_schedule(
        Some(&saved),
        Frequency::Daily,
        FrequencyChange::Unchanged,
        9,
        0,
    )
    .unwrap();
    assert!(matches!(edited, Recurrence::Daily { ref zone, .. } if zone.name() == "Etc/UTC"));
}

#[gpui::test]
async fn long_routine_delete_confirmation_keeps_actions_in_short_window(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, RoutineDefinition, RoutineId, RoutineRevision, Scope,
        SeatId, ValidatedZone,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let payload = executor
        .block_on(runtime.author_routine_input(project, "Do the work".to_owned()))
        .unwrap();
    let routine = RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        target: SeatId::new(),
        work: PinnedRoutineWork {
            outcome: "A long routine name ".repeat(100),
            done_condition: "Done".into(),
            payload,
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC").unwrap(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    };
    routine.validate().unwrap();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| super::RoutinesView::new(data, HashMap::new(), window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.confirm_delete = Some(routine);
            view.mount_delete_dialog(Rc::new(()), window, cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for label in ["Cancel", "Delete routine"] {
            let action = snapshots
                .iter()
                .find(|item| item.label() == Some(label))
                .unwrap();
            assert!(
                action.bounds().top() >= gpui::px(0.)
                    && action.bounds().bottom() <= window.bounds().size.height,
                "{label} outside window: {:?}",
                action.bounds()
            );
        }
    });
    let before = window.debug_bounds("routine-delete-copy").unwrap();
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(380.), gpui::px(220.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-200.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let after = window.debug_bounds("routine-delete-copy").unwrap();
    assert!(after.top() < before.top(), "long confirmation must scroll");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let old = view.delete_dialog.as_ref().unwrap().0.clone().unwrap();
            view.set_delete_visible(false, window, cx);
            assert!(view.confirm_delete.is_some());
            assert!(view.delete_dialog.as_ref().unwrap().0.is_none());
            view.set_delete_visible(true, window, cx);
            assert_ne!(view.delete_dialog.as_ref().unwrap().0.as_ref(), Some(&old));
            assert!(view.confirm_delete.is_some());
        });
    });
}

#[gpui::test]
async fn routine_editor_hides_and_restores_its_draft_with_destination(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use gpui_component::WindowExt as _;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                std::collections::HashMap::from([(seat, ("Worker".into(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Kept draft", window, cx));
            view.set_editor_visible(false, window, cx);
        });
        assert!(!window.has_active_dialog(cx));
        assert_eq!(view.read(cx).outcome_input.read(cx).value(), "Kept draft");
        view.update(cx, |view, cx| view.set_editor_visible(true, window, cx));
        assert!(window.has_active_dialog(cx));
        assert_eq!(view.read(cx).outcome_input.read(cx).value(), "Kept draft");
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(
            !window.has_active_dialog(cx),
            "Escape closes the remounted editor"
        );
        assert!(!view.read(cx).editor_open);
    });
}

#[gpui::test]
async fn invalid_time_disables_save_and_shows_feedback_after_blur(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{AppContext as _, Focusable as _};
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root_view, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".into(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(800.)));
    window.update(|window, cx| {
        window.activate_window();
        view.update(cx, |view, cx| view.open_editor(None, window, cx));
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    window.update(|window, cx| {
        view.read(cx)
            .time_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_input("25:00");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, cx| {
        assert_eq!(&*view.read(cx).time_input.read(cx).value(), "25:00");
        assert!(window.is_window_active());
        assert!(
            view.read(cx)
                .time_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .find(|item| item.label() == Some("Save"))
                .unwrap()
                .disabled(),
            Some(true)
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Enter a valid local time, such as 09:00."))
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        assert!(view.read(cx).editor_open);
        assert_eq!(&*view.read(cx).time_input.read(cx).value(), "25:00");
        view.read(cx)
            .outcome_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        window.simulate_next_frame(cx);
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Enter a valid local time, such as 09:00."))
        )
    });
    window.update(|window, cx| {
        view.read(cx)
            .time_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx)
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("09:00");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Enter a valid local time, such as 09:00."))
        );
        assert_ne!(
            snapshots
                .iter()
                .find(|item| item.label() == Some("Save"))
                .unwrap()
                .disabled(),
            Some(true)
        );
    });
}

#[gpui::test]
async fn no_seats_disables_routine_creation(test_cx: &mut gpui::TestAppContext) {
    use crate::view_model::{RosterAvailability, SeatRoster};
    use gpui::AppContext as _;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root_view, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| super::RoutinesView::new(data, HashMap::new(), window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    for availability in [
        RosterAvailability::Loading,
        RosterAvailability::Unavailable,
        RosterAvailability::Available,
    ] {
        let roster = SeatRoster {
            project_name: Some("Scratch".into()),
            availability,
            seats: Vec::new(),
        };
        window.update(|window, cx| {
            view.update(cx, |view, cx| view.set_roster(project, &roster, cx));
            window.draw(cx).clear(cx);
        });
        let bounds = window.update(|window, _| {
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            let create = snapshots
                .iter()
                .find(|item| item.label() == Some("New routine"))
                .expect("create control");
            assert_eq!(
                create.disabled(),
                Some(true),
                "creation disabled for {availability:?}"
            );
            create.bounds()
        });
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.update(|_, cx| assert!(!view.read(cx).editor_open));
    }
    let roster = crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated);
    let bounds = window.update(|window, cx| {
        view.update(cx, |view, cx| view.set_roster(project, &roster, cx));
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let create = snapshots
            .iter()
            .find(|item| item.label() == Some("New routine"))
            .unwrap();
        assert_ne!(
            create.disabled(),
            Some(true),
            "creation enabled after seats load"
        );
        create.bounds()
    });
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.editor_open);
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Keep draft", window, cx));
            view.set_roster(project, &SeatRoster::load_error("Scratch".into()), cx);
            assert!(view.editor_open);
            assert_eq!(view.outcome_input.read(cx).value(), "Keep draft");
        });
    });
}

#[gpui::test]
fn date_picker_calendar_scrolls_in_a_short_window(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, div, prelude::*};
    struct Root(gpui::Entity<gpui_component::date_picker::DatePickerState>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div().size_full().child(
                gpui_component::date_picker::DatePicker::new(&self.0).placeholder("Choose date"),
            )
        }
    }
    cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let date = cx.new(|cx| gpui_component::date_picker::DatePickerState::new(window, cx));
        *capture.borrow_mut() = Some(date.clone());
        let root = cx.new(|_| Root(date));
        gpui_kit::base::Root::new(root, window, cx)
    });
    let state = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(100.)));
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Date"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    let last = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let dates = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|item| {
                item.label().is_some_and(|label| {
                    label.len() == 10
                        && label.as_bytes().get(4) == Some(&b'-')
                        && label.as_bytes().get(7) == Some(&b'-')
                })
            })
            .collect::<Vec<_>>();
        assert!(!dates.is_empty(), "calendar is open");
        dates
            .iter()
            .max_by(|left, right| {
                left.bounds()
                    .bottom()
                    .partial_cmp(&right.bounds().bottom())
                    .unwrap()
            })
            .unwrap()
            .label()
            .unwrap()
            .to_owned()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(150.), gpui::px(60.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    let target = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some(last.as_str()))
            .unwrap();
        let bounds = date.bounds();
        assert!(
            bounds.top() >= gpui::px(0.) && bounds.bottom() <= window.viewport_size().height,
            "last date remains clipped: {bounds:?}"
        );
        bounds.center()
    });
    window.simulate_click(target, gpui::Modifiers::default());
    window.update(|_, cx| {
        assert!(
            state.read(cx).date().is_some(),
            "choosing a visible date updates the picker"
        )
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(110.)));
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let fallback_header = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(100.), gpui::px(80.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let header = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        assert!(
            header.top() < fallback_header.top() - gpui::px(4.),
            "without room for a selectable date row, the whole popup scrolls"
        );
    });
    window.simulate_keystrokes("escape");
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(130.)));
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let (heading, date_before) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let heading = items
            .iter()
            .find(|item| item.label() == Some("‹"))
            .expect("previous month control")
            .bounds();
        let date = items
            .iter()
            .find(|item| item.label() == Some(last.as_str()))
            .unwrap()
            .bounds();
        (heading, date)
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(100.), gpui::px(80.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let after = items
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        let date_after = items
            .iter()
            .find(|item| item.label() == Some(last.as_str()))
            .unwrap()
            .bounds();
        assert!(
            (heading.top() - after.top()).abs() <= gpui::px(4.),
            "calendar header stays pinned while the dates scroll: {heading:?} -> {after:?}"
        );
        assert!(
            date_after.top() < date_before.top(),
            "wheel must move the date body"
        );
    });
}

#[gpui::test]
fn date_picker_keeps_time_and_presets_reachable_when_dates_scroll(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, div, prelude::*};
    struct Root(gpui::Entity<gpui_component::date_picker::DatePickerState>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let presets = (0..6)
                .map(|index| {
                    gpui_component::date_picker::DateRangePreset::date_time(
                        format!("Clear {index}"),
                        gpui_component::date_picker::DateTime::Single(None),
                    )
                })
                .collect();
            div()
                .size_full()
                .child(gpui_component::date_picker::DatePicker::new(&self.0).presets(presets))
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(move |window, cx| {
        let date = cx.new(|cx| {
            gpui_component::date_picker::DatePickerState::new(window, cx)
                .time_precision(gpui_component::time_field::TimePrecision::Minute)
        });
        let root = cx.new(|_| Root(date));
        gpui_kit::base::Root::new(root, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(220.)));
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Date"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let (heading, preset, time, last) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let heading = items
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        let preset = items
            .iter()
            .find(|item| item.label() == Some("Clear 5"))
            .unwrap()
            .bounds();
        assert!(
            preset.top() >= gpui::px(0.) && preset.bottom() <= window.viewport_size().height,
            "last preset is visible"
        );
        let last = items
            .iter()
            .filter(|item| {
                item.label().is_some_and(|label| {
                    label.len() == 10 && label.as_bytes().get(4) == Some(&b'-')
                })
            })
            .max_by(|a, b| {
                a.bounds()
                    .bottom()
                    .partial_cmp(&b.bounds().bottom())
                    .unwrap()
            })
            .unwrap();
        let time = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::TimeInput))
            .expect("time input")
            .bounds();
        assert!(
            time.top() >= gpui::px(0.) && time.bottom() <= window.viewport_size().height,
            "time input is visible"
        );
        (
            heading,
            preset,
            time,
            (last.label().unwrap().to_owned(), last.bounds()),
        )
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(180.), gpui::px(80.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let after = items
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        let preset_after = items
            .iter()
            .find(|item| item.label() == Some("Clear 5"))
            .unwrap()
            .bounds();
        let date_after = items
            .iter()
            .find(|item| item.label() == Some(last.0.as_str()))
            .unwrap()
            .bounds();
        let time_after = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::TimeInput))
            .unwrap()
            .bounds();
        assert!(
            (time_after.top() - time.top()).abs() <= gpui::px(4.)
                && time_after.bottom() <= window.viewport_size().height,
            "time stays visible and pinned"
        );
        assert!(
            (after.top() - heading.top()).abs() <= gpui::px(4.),
            "month navigation must remain pinned"
        );
        assert!(
            (preset_after.top() - preset.top()).abs() <= gpui::px(4.),
            "preset must remain pinned"
        );
        assert!(date_after.top() < last.1.top(), "wheel moves the date rows");
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(159.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let header = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(180.), gpui::px(65.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        assert!(
            after.top() < header.top() - gpui::px(4.),
            "insufficient space for controls uses whole-surface fallback"
        );
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(110.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(180.), gpui::px(65.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let time = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.role() == Some(gpui::Role::TimeInput))
            .unwrap()
            .bounds();
        assert!(
            time.top() >= gpui::px(0.) && time.bottom() <= window.viewport_size().height,
            "whole-surface fallback reveals the time input: {time:?}"
        );
    });
}

#[gpui::test]
fn date_picker_time_pin_threshold_includes_calendar_gap(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, div, prelude::*};
    struct Root(gpui::Entity<gpui_component::date_picker::DatePickerState>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .size_full()
                .child(gpui_component::date_picker::DatePicker::new(&self.0))
        }
    }
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let date = cx.new(|cx| {
            gpui_component::date_picker::DatePickerState::new(window, cx)
                .time_precision(gpui_component::time_field::TimePrecision::Minute)
        });
        let root = cx.new(|_| Root(date));
        gpui_kit::base::Root::new(root, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(161.)));
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Date"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let before = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds()
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(100.), gpui::px(80.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let after = items
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds();
        let time = items
            .iter()
            .find(|item| item.role() == Some(gpui::Role::TimeInput))
            .unwrap()
            .bounds();
        assert!(
            after.top() < before.top() - gpui::px(4.),
            "a viewport short of the full row plus gap scrolls the whole surface"
        );
        assert!(
            time.top() >= gpui::px(0.) && time.bottom() <= window.viewport_size().height,
            "time remains reachable"
        );
    });
}

#[gpui::test]
fn date_picker_selects_a_calendar_date_with_keyboard(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, div, prelude::*};
    struct Root(gpui::Entity<gpui_component::date_picker::DatePickerState>);
    impl gpui::Render for Root {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            div()
                .size_full()
                .child(gpui_component::date_picker::DatePicker::new(&self.0))
        }
    }
    cx.update(crate::theme::init_test_app);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let date = cx.new(|cx| gpui_component::date_picker::DatePickerState::new(window, cx));
        *capture.borrow_mut() = Some(date.clone());
        let root = cx.new(|_| Root(date));
        gpui_kit::base::Root::new(root, window, cx)
    });
    let state = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(160.)));
    window.update(|window, cx| {
        window.activate_window();
        window.draw(cx).clear(cx);
        window.focus_next(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("‹")),
            "Enter opens calendar"
        );
    });
    window.simulate_keystrokes("enter");
    let first = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        state
            .read(cx)
            .date()
            .start()
            .expect("Enter selects highlighted day")
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(100.)));
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down");
    let mut target = first;
    for _ in 0..7 {
        target = target.succ_opt().unwrap();
    }
    let revealed = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let label = target.to_string();
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some(label.as_str()))
            .expect("highlighted day")
            .bounds();
        assert!(
            date.top() >= gpui::px(0.) && date.bottom() <= window.viewport_size().height,
            "keyboard day must be revealed: {date:?}"
        );
        date
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(100.), gpui::px(50.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let label = target.to_string();
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some(label.as_str()))
            .unwrap()
            .bounds();
        assert!(
            date.top() > revealed.top(),
            "opposite wheel remains effective after redraw"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            state.read(cx).date().start(),
            Some(target),
            "Down moves seven days before activation"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("down escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items.iter().any(|item| item.label() == Some("‹")),
            "Escape closes calendar"
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Date") && item.focused() == Some(true)),
            "Escape restores date focus"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            state.read(cx).date().start(),
            Some(target),
            "reopening restores the saved cursor, not the abandoned one"
        );
    });
    window.simulate_resize(gpui::size(gpui::px(400.), gpui::px(160.)));
    window.simulate_keystrokes("enter");
    let previous = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("‹"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(previous, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let chosen = state.read(cx).date().start().unwrap();
        assert_ne!(chosen, target, "month browsing updates the keyboard cursor");
        assert!(
            chosen.to_string().ends_with("-01"),
            "browse starts the cursor in the visible month"
        );
    });
}

#[gpui::test]
async fn tab_reveals_routine_schedule_in_short_window(test_cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, Focusable as _};
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Scratch",
        root.path().to_path_buf(),
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("view");
    window.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(442.0)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| view.update(cx, |view, cx| view.open_editor(None, window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::ComboBox)
                    && item.label() == Some("Date")),
            "the date picker has a stable accessible name"
        );
        view.read(cx)
            .outcome_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    let mut reached = false;
    for _ in 0..10 {
        window.update(|window, cx| {
            window.focus_next(cx);
        });
        let result = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Once") && item.focused() == Some(true))
                .map(|item| item.bounds())
        });
        if let Some(bounds) = result {
            assert!(
                bounds.bottom() <= gpui::px(362.0),
                "focused schedule clipped: {bounds:?}"
            );
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches Schedule");
    let mut date_focused = false;
    for _ in 0..15 {
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        date_focused = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Date") && item.focused() == Some(true))
        });
        if date_focused {
            break;
        }
    }
    assert!(date_focused, "Date is keyboard reachable");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.outcome_input.update(cx, |input, cx| {
                input.set_value("Preserve draft", window, cx)
            })
        })
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Date"))
            .expect("date field")
            .bounds();
        let clip = view.read(cx).editor_scroll.bounds();
        assert!(
            date.top() >= clip.top() && date.bottom() <= clip.bottom(),
            "Date remains visible at the supported minimum: {date:?}, {clip:?}"
        );
    });
    // Stress the popup's clipping behavior below the app's supported minimum height.
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(400.)));
    window.simulate_keystrokes("enter");
    let partial_delta = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items.iter().any(|item| item.label() == Some("‹")),
            "calendar opens"
        );
        let date = items
            .iter()
            .find(|item| item.label() == Some("Date"))
            .expect("date field")
            .bounds();
        let clip = view.read(cx).editor_scroll.bounds();
        clip.bottom() - date.size.height / 2. - date.top()
    });
    let scroll_position = window.update(|_, cx| {
        let clip = view.read(cx).editor_scroll.bounds();
        gpui::point(clip.right() - gpui::px(2.), clip.top() + gpui::px(10.))
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), partial_delta)),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let date = items
            .iter()
            .find(|item| item.label() == Some("Date"))
            .expect("date field")
            .bounds();
        let clip = view.read(cx).editor_scroll.bounds();
        assert!(
            date.top() < clip.bottom() && date.bottom() > clip.bottom(),
            "date is partially clipped: {date:?}, {clip:?}"
        );
        assert!(
            items.iter().any(|item| item.label() == Some("‹")),
            "partially visible date keeps calendar open"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let date = items
            .iter()
            .find(|item| item.label() == Some("Date"))
            .expect("date field");
        let clip = view.read(cx).editor_scroll.bounds();
        assert!(
            date.bounds().top() >= clip.bottom(),
            "Date must be fully outside the editor viewport: {:?}, {clip:?}",
            date.bounds()
        );
        assert!(
            !items.iter().any(|item| item.label() == Some("‹")),
            "calendar closes after date leaves the editor viewport"
        );
        assert!(
            !date.visible(),
            "dismissal must not scroll the clipped field back into view: {:?}",
            date.bounds()
        );
        assert_eq!(
            view.read(cx).editor_scroll.offset().y,
            gpui::px(0.),
            "the user's upward wheel remains at the top"
        );
        assert!(
            view.read(cx).editor_open,
            "closing calendar keeps editor open"
        );
        assert_eq!(
            view.read(cx).outcome_input.read(cx).value(),
            "Preserve draft"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = view.read(cx).date_picker.read(cx).focus_handle(cx);
        focus.focus(window, cx);
    });
    window.simulate_keystrokes("enter");
    let newer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("‹")),
            "calendar reopens while field is visible"
        );
        let focus = view.read(cx).outcome_input.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        focus
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.update(|window, cx| {
        assert!(
            newer.is_focused(window),
            "automatic dismissal preserves newer input focus"
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("‹")),
            "calendar stays closed"
        );
        assert_eq!(
            view.read(cx).outcome_input.read(cx).value(),
            "Preserve draft"
        );
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-1000.))),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focus = view.read(cx).date_picker.read(cx).focus_handle(cx);
        focus.focus(window, cx);
    });
    window.simulate_resize(gpui::size(gpui::px(180.), gpui::px(442.)));
    window.simulate_keystrokes("enter");
    let (last_label, calendar_y) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items.iter().any(|item| item.label() == Some("‹")),
            "calendar is open"
        );
        let last = items
            .iter()
            .filter(|item| {
                item.label().is_some_and(|label| {
                    label.len() == 10 && label.as_bytes().get(4) == Some(&b'-')
                })
            })
            .max_by(|a, b| a.bounds().right().partial_cmp(&b.bounds().right()).unwrap())
            .expect("calendar dates");
        (last.label().unwrap().to_owned(), last.bounds().center().y)
    });
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(80.), calendar_y),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-1000.), gpui::px(0.))),
        ..Default::default()
    });
    let last = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some(last_label.as_str()))
            .unwrap()
            .bounds();
        assert!(
            date.left() >= gpui::px(0.) && date.right() <= window.viewport_size().width,
            "horizontal wheel reveals rightmost date: {date:?}"
        );
        date.center()
    });
    window.simulate_click(last, gpui::Modifiers::default());
    let mut target = window.update(|_, cx| {
        view.read(cx)
            .date_picker
            .read(cx)
            .date()
            .start()
            .expect("revealed date remains clickable")
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    for _ in 0..6 {
        target = target.pred_opt().unwrap();
    }
    window.simulate_keystrokes("left left left left left left");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let label = target.to_string();
        let date = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some(label.as_str()))
            .unwrap()
            .bounds();
        assert!(
            date.left() >= gpui::px(0.) && date.right() <= window.viewport_size().width,
            "keyboard reveals the leftmost day: {date:?}"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(
            view.read(cx).date_picker.read(cx).date().start(),
            Some(target),
            "keyboard selects the revealed date in the routine editor"
        );
        assert_eq!(
            view.read(cx).outcome_input.read(cx).value(),
            "Preserve draft"
        );
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).editor_open,
            "first Escape keeps routine editor open"
        );
        assert_eq!(
            view.read(cx).outcome_input.read(cx).value(),
            "Preserve draft"
        );
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !items.iter().any(|item| item.label() == Some("‹")),
            "first Escape closes calendar"
        );
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Date") && item.focused() == Some(true)),
            "first Escape restores Date focus, actual {:?} expected {:?}",
            window.focused(cx),
            view.read(cx).date_picker.read(cx).focus_handle(cx)
        );
    });
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        assert!(
            !view.read(cx).editor_open,
            "second Escape closes routine editor"
        )
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises both mounted recurrence menus and their selected rows."
)]
async fn routine_day_menus_check_and_reveal_the_selected_day(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (root, runtime, executor, project_data) =
        crate::runtime_data::test_support::local_project_fixture();
    let seat = hull_core::SeatId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project_data.project(),
        "Scratch",
        root.path().to_path_buf(),
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_editor(None, window, cx));
        window.draw(cx).clear(cx);
    });
    let seat = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Seat"))
            .expect("seat selector")
            .bounds()
            .center()
    });
    window.simulate_click(seat, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let menu = snapshots
            .iter()
            .find(|item| item.role() == Some(gpui::Role::Menu))
            .expect("seat menu");
        assert!(menu.bounds().size.height < gpui::px(204.));
        assert!(snapshots.iter().any(|item| item.label() == Some("Worker")));
    });
    window.simulate_keystrokes("escape");
    for (frequency, field, selected) in [
        (
            Frequency::Weekly(jiff::civil::Weekday::Sunday),
            "Day of week",
            "Sunday",
        ),
        (Frequency::Monthly(31), "Day of month", "31"),
    ] {
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select_frequency(frequency, window, cx);
            });
            window.draw(cx).clear(cx);
        });
        window.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(gpui::px(380.), gpui::px(250.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-600.))),
            ..Default::default()
        });
        let bounds = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            snapshots
                .iter()
                .find(|item| item.label() == Some(field) && item.visible())
                .unwrap_or_else(|| {
                    panic!(
                        "missing {field}: {:?}",
                        snapshots
                            .iter()
                            .filter_map(|item| item.label())
                            .collect::<Vec<_>>()
                    )
                })
                .bounds()
        });
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            let menu = snapshots
                .iter()
                .find(|item| item.role() == Some(gpui::Role::Menu))
                .unwrap_or_else(|| panic!("{field} menu missing after click at {bounds:?}"))
                .bounds();
            let mut rows = snapshots
                .iter()
                .filter(|item| item.role() == Some(gpui::Role::MenuItem))
                .collect::<Vec<_>>();
            rows.sort_by(|left, right| {
                left.bounds()
                    .top()
                    .partial_cmp(&right.bounds().top())
                    .unwrap()
            });
            let labels = rows
                .iter()
                .filter_map(|item| item.label())
                .collect::<Vec<_>>();
            let expected = if field == "Day of week" {
                [
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                    "Sunday",
                ]
                .iter()
                .map(|label| (*label).to_owned())
                .collect::<Vec<_>>()
            } else {
                (1..=31).map(|day| day.to_string()).collect::<Vec<_>>()
            };
            assert_eq!(
                labels,
                expected.iter().map(String::as_str).collect::<Vec<_>>()
            );
            assert_eq!(menu.size.width, gpui::px(200.));
            assert!(
                menu.size.height <= gpui::px(212.),
                "{field} menu exceeds the viewport cap: {menu:?}"
            );
            assert!(
                rows.iter()
                    .all(|item| item.bounds().size.height == gpui::px(28.))
            );
            assert_eq!(
                rows.iter()
                    .filter(|item| item.checked() == Some(true))
                    .count(),
                1
            );
            let row = rows
                .into_iter()
                .find(|item| item.label() == Some(selected))
                .expect("selected day");
            assert_eq!(row.checked(), Some(true), "selected day is checked");
            assert!(
                row.bounds().top() >= menu.top() && row.bounds().bottom() <= menu.bottom(),
                "selected {selected} {:?} outside menu {menu:?}",
                row.bounds()
            );
        });
        if field == "Day of month" {
            window.simulate_keystrokes("up up enter");
            window.update(|_, cx| {
                assert!(matches!(view.read(cx).frequency, Frequency::Monthly(30)));
            });
        } else {
            window.simulate_keystrokes("escape");
        }
    }
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

async fn wait_for_routine_view_idle(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
) {
    crate::notification_test_support::wait_for_view(
        window,
        view,
        std::time::Duration::from_secs(5),
        |view, _| !view.state.loading && !view.mutation_busy,
    )
    .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a mounted edit of a complex verified payload."
)]
async fn editing_metadata_preserves_complex_routine_input(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use hull_core::{
        ContentBlock, CreateRoutineInput, Message, MessageId, MissedRunPolicy, PinnedRoutineWork,
        ProjectId, Role, RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, TaskId,
        ValidatedZone,
    };
    use hull_runtime::Runtime;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let routine = RoutineId::new();
    let artifact_root = root.path().join("artifacts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("runtime");
    executor
        .block_on(runtime.create_project(project, "Scratch".into(), root.path().to_owned()))
        .expect("project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .expect("seat");
    let messages = vec![
        Message::new(
            MessageId::new(),
            Role::User,
            vec![
                ContentBlock::Text {
                    text: "First block".into(),
                },
                ContentBlock::Text {
                    text: "Second block".into(),
                },
            ],
        ),
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Another message".into(),
            }],
        ),
    ];
    let payload = executor
        .block_on(runtime.write_task_execution_input_artifact(project, TaskId::new(), messages))
        .expect("payload");
    let input_path = artifact_root.join(payload.path.as_str());
    let original = std::fs::read(&input_path).expect("original bytes");
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).expect("scope"),
        target: seat,
        work: PinnedRoutineWork {
            outcome: "Daily check".into(),
            done_condition: "Done".into(),
            payload: payload.clone(),
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC").expect("zone"),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    };
    executor
        .block_on(runtime.create_routine(CreateRoutineInput {
            scheduled_at: Timestamp::now(),
            definition: definition.clone(),
        }))
        .expect("created");
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Scratch",
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("view");
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(Some(&definition), window, cx)
        })
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| view.instruction_load_task.is_none(),
    )
    .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Updated title", window, cx));
            view.begin_save(window, cx);
        })
    });
    wait_for_routine_view_idle(window, &view).await;
    let saved = executor
        .block_on(runtime.routine(project, routine))
        .expect("lookup")
        .expect("routine")
        .definition;
    assert_eq!(
        saved.revision,
        RoutineRevision::FIRST.next().expect("revision")
    );
    assert_eq!(saved.work.outcome, "Updated title");
    assert_eq!(saved.work.payload, payload);
    assert_eq!(std::fs::read(&input_path).expect("saved bytes"), original);

    std::fs::write(&input_path, "corrupt").expect("damage payload");
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_editor(Some(&saved), window, cx))
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| view.instruction_load_task.is_none(),
    )
    .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Must not save", window, cx));
            view.begin_save(window, cx);
        })
    });
    wait_for_routine_view_idle(window, &view).await;
    let after = executor
        .block_on(runtime.routine(project, routine))
        .expect("lookup")
        .expect("routine")
        .definition;
    assert_eq!(after.revision, saved.revision);
    assert_eq!(after.work, saved.work);
}

async fn wait_for_routine_rows(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::RoutinesView>,
    expected_rows: usize,
    timeout: std::time::Duration,
) {
    crate::notification_test_support::wait_for_view(window, view, timeout, |view, _| {
        view.state.rows.len() == expected_rows
            && !view.state.loading
            && view.state.paging_state == RoutinePagingState::Idle
    })
    .await;
}

#[gpui::test]
async fn enabled_routine_retry_preserves_original_schedule_time(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    use gpui::AppContext as _;
    use hull_core::{
        CreateRoutineInput, MissedRunPolicy, PinnedRoutineWork, RoutineDefinition, RoutineId,
        RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .unwrap();
    let payload = executor
        .block_on(runtime.author_routine_input(project, "Do the work".into()))
        .unwrap();
    let scheduled_at = Timestamp::from_utc("2099-05-01T08:59:00Z".parse().unwrap()).unwrap();
    let expected_due = Timestamp::from_utc("2099-05-01T09:00:00Z".parse().unwrap()).unwrap();
    let routine = RoutineId::new();
    let command = super::PendingCommand::Create(CreateRoutineInput {
        scheduled_at,
        definition: RoutineDefinition {
            id: routine,
            revision: RoutineRevision::FIRST,
            scope: Scope::of_project(project),
            target: seat,
            work: PinnedRoutineWork {
                outcome: "Enabled retry".into(),
                done_condition: "Done".into(),
                payload,
            },
            recurrence: Recurrence::Daily {
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: ValidatedZone::parse("Etc/UTC").unwrap(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        },
    });
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER enabled_retry_fail BEFORE INSERT ON routines BEGIN SELECT RAISE(ABORT, 'scratch save failure'); END").unwrap();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".into(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.submit_command(command, cx);
        })
    });
    window
        .real_condition(&view, "failed enabled create", |view, _| {
            !view.mutation_busy && view.pending_command.is_some() && view.save_failure.is_some()
        })
        .await;
    connection
        .execute_batch("DROP TRIGGER enabled_retry_fail")
        .unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.retry_command(cx)));
    wait_for_routine_rows(window, &view, 1, Duration::from_secs(5)).await;
    let saved = executor
        .block_on(runtime.routine(project, routine))
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.definition.next_due.unwrap().resolved_at,
        Some(expected_due)
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the mounted save failure and explicit retry through the routine list."
)]
async fn retrying_a_failed_routine_save_reloads_the_list(test_cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, Focusable as _};
    use hull_core::{
        CreateRoutineInput, MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition,
        RoutineId, RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Scratch".into(), root.path().to_owned()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .unwrap();
    let message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Original instruction".into(),
        }],
    );
    let payload = executor
        .block_on(runtime.write_task_execution_input_artifact(
            project,
            hull_core::TaskId::new(),
            vec![message.clone(), message],
        ))
        .unwrap();
    let original = RoutineId::new();
    executor
        .block_on(runtime.create_routine(CreateRoutineInput {
            scheduled_at: Timestamp::now(),
            definition: RoutineDefinition {
                id: original,
                revision: RoutineRevision::FIRST,
                scope: Scope::of_project(project),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Original".into(),
                    done_condition: "Done".into(),
                    payload,
                },
                recurrence: Recurrence::Daily {
                    at_local: jiff::civil::time(9, 0, 0, 0),
                    zone: ValidatedZone::parse("Etc/UTC").unwrap(),
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        }))
        .unwrap();
    executor
        .block_on(
            runtime.set_routine_paused(hull_core::SetRoutinePausedInput {
                routine: original,
                expected_revision: RoutineRevision::FIRST,
                paused_at: Timestamp::now(),
                paused: true,
            }),
        )
        .unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER capture_fail BEFORE INSERT ON routines BEGIN SELECT RAISE(ABORT, 'scratch save failure'); END").unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Scratch",
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".into(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    wait_for_routine_rows(window, &view, 1, Duration::from_secs(5)).await;
    for (width, height) in [(760., 800.), (1280., 800.), (1280., 500.)] {
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        let card = window
            .debug_bounds("routine-card")
            .expect("visible routine card");
        assert_eq!(card.size.height, gpui::px(126.));
    }
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.frequency = Frequency::Once;
            view.date_picker.update(cx, |picker, cx| {
                picker.set_date(
                    super::Date::Single(Some("2001-01-01".parse().unwrap())),
                    window,
                    cx,
                );
            });
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Earlier draft", window, cx));
            view.instruction_input
                .update(cx, |input, cx| input.set_value("Do the work", window, cx));
            view.time_input
                .update(cx, |input, cx| input.set_value("09:00", window, cx));
        });
        window.draw(cx).clear(cx);
    });
    let (enabled, switch_bounds, viewport, scroll_offset) = window.update(|window, cx| {
        let focus = view.read(cx).create_enabled_focus.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let item = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Enable routine when created"))
            .unwrap();
        assert!(item.visible(), "focused switch must be revealed");
        window.draw(cx).clear(cx);
        let settled = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Enable routine when created"))
            .unwrap();
        assert_eq!(
            item.bounds(),
            settled.bounds(),
            "switch must be settled before clicking"
        );
        let scroll = &view.read(cx).editor_scroll;
        (
            item.bounds().center(),
            item.bounds(),
            scroll.bounds(),
            scroll.offset(),
        )
    });
    window.simulate_click(enabled, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Enabled · starts paused")),
            "the Off switch explains that the routine starts paused: click={enabled:?}, switch={switch_bounds:?}, viewport={viewport:?}, offset={scroll_offset:?}, enabled={}",
            view.read(cx).create_enabled
        );
        view.update(cx, |view, cx| {
            assert!(!view.create_enabled, "switch turns creation off");
            view.begin_save(window, cx);
            assert_eq!(
                view.editor_error,
                Some("Choose a future time for a paused one-off routine.")
            );
            assert!(view.pending_author.is_none());
            assert_eq!(view.outcome_input.read(cx).value(), "Earlier draft");
            view.frequency = Frequency::Daily;
            view.begin_save(window, cx);
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Retry check", window, cx));
        })
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save the previous draft."))
        },
    )
    .await;
    let stale_dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(!items.iter().any(|item| item.label() == Some("Retry")));
        items
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(stale_dismiss.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.editor_open);
            assert_eq!(view.outcome_input.read(cx).value(), "Retry check");
            assert!(view.stale_save_failure.is_none());
            view.begin_save(window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    let dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.editor_open);
            assert!(view.save_failure.is_none());
            assert_eq!(view.outcome_input.read(cx).value(), "Retry check");
            assert!(
                view.outcome_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
            view.begin_save(window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    connection
        .execute_batch("DROP TRIGGER capture_fail")
        .unwrap();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    wait_for_routine_rows(window, &view, 2, Duration::from_secs(5)).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            !view.state.error,
            "successful retry must leave a readable list"
        );
        assert!(!view.editor_open);
    });
    let routines = executor
        .block_on(runtime.list_routines(project, 0, 20))
        .unwrap()
        .routines;
    assert_eq!(routines.len(), 2);
    let created = routines
        .iter()
        .find(|routine| routine.definition.work.outcome == "Retry check")
        .unwrap();
    assert!(
        !created.definition.enabled,
        "Retry retains the paused draft"
    );
    assert_eq!(created.definition.paused_ranges.len(), 1);
    assert!(created.definition.paused_ranges[0].resumed_at.is_none());
    executor
        .block_on(
            runtime.set_routine_paused(hull_core::SetRoutinePausedInput {
                routine: created.definition.id,
                expected_revision: created.definition.revision,
                paused_at: Timestamp::now(),
                paused: false,
            }),
        )
        .unwrap();
    let resumed = executor
        .block_on(runtime.list_routines(project, 0, 20))
        .unwrap()
        .routines;
    let resumed = resumed
        .iter()
        .find(|routine| routine.definition.id == created.definition.id)
        .unwrap();
    assert!(resumed.definition.enabled);
    assert!(resumed.definition.paused_ranges[0].resumed_at.is_some());
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    connection.execute_batch("CREATE TRIGGER edit_fail BEFORE UPDATE ON routines BEGIN SELECT RAISE(ABORT, 'scratch edit failure'); END").unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let routine = view
                .state
                .rows
                .iter()
                .find(|item| item.id == original)
                .unwrap()
                .clone();
            view.open_editor(Some(&routine), window, cx);
        });
    });
    window
        .condition(&view, |view, _| view.instruction_loaded)
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(!view.instruction_editable);
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Edited title", window, cx));
            view.begin_save(window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save routine."))
        },
    )
    .await;
    window
        .condition(&view, |view, _| {
            !view.mutation_busy && view.pending_command.is_some()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view.pending_author.is_none());
        assert!(matches!(&view.pending_command, Some(super::PendingCommand::Edit(input)) if input.routine == original && view.editing.as_ref().is_some_and(|editing| input.expected_revision == editing.revision)));
    });
    window.executor().advance_clock(Duration::from_secs(9));
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast::<super::RoutinesView>(cx));
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Retry"))
            .unwrap()
            .bounds()
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Changed again", window, cx));
        });
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.label() == Some("Retry")),
            "changed draft must not replay the old edit"
        );
        view.update(cx, |view, cx| {
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Edited title", window, cx));
        });
        window.draw(cx).clear(cx);
    });
    let (selection, failure, command, author) = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.selection,
            view.save_failure.clone().expect("first failed edit"),
            view.pending_command.clone(),
            view.pending_author.as_ref().map(|author| author.request),
        )
    });
    let retained_retry = |cx: &mut gpui::App| {
        view.update(cx, |view, cx| {
            view.retry_save(selection, (&failure, &command, author), cx)
        })
    };
    window.update(|_, cx| assert!(retained_retry(cx), "first Retry is admitted"));
    window.condition(&view, |view, _| !view.mutation_busy).await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).pending_command == command,
            "second failure must retain the exact submitted edit"
        );
        assert_eq!(
            view.read(cx)
                .pending_author
                .as_ref()
                .map(|author| author.request),
            author
        );
        assert!(
            !retained_retry(cx),
            "first failure's retained Retry must not submit for a second equal failure"
        );
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save routine."))
        },
    )
    .await;
    window.executor().advance_clock(Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
    connection.execute_batch("DROP TRIGGER edit_fail").unwrap();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| !view.mutation_busy && !view.editor_open)
        .await;
    assert!(
        executor
            .block_on(runtime.list_routines(project, 0, 20))
            .unwrap()
            .routines
            .iter()
            .any(|item| item.definition.id == original
                && item.definition.work.outcome == "Edited title")
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn failed_routine_save_allows_editing_but_does_not_survive_a_project_switch(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    let original = data.clone();
    let other_root = tempfile::tempdir().unwrap();
    let mut other_host =
        crate::runtime_data::test_support::start_test_host(other_root.path().to_owned()).unwrap();
    let other_project = crate::runtime_data::test_support::create_host_project(&other_host);
    let seat = hull_core::SeatId::new();
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".into(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.frequency = Frequency::Daily;
            view.outcome_input
                .update(cx, |input, cx| input.set_value("First draft", window, cx));
            view.time_input
                .update(cx, |input, cx| input.set_value("09:00", window, cx));
            view.instruction_input
                .update(cx, |input, cx| input.set_value("Do the work", window, cx));
            view.begin_save(window, cx);
        });
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| !view.mutation_busy && view.pending_author.is_some(),
    )
    .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.editor_open);
            assert_eq!(view.outcome_input.read(cx).value(), "First draft");
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Edited draft", window, cx));
            view.begin_save(window, cx);
        });
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| {
            !view.mutation_busy
                && view
                    .pending_author
                    .as_ref()
                    .is_some_and(|author| author.title == "Edited draft")
        },
    )
    .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    for target in [other_project, original] {
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(target, Some(HashMap::new()), window, cx)
            });
            assert!(!view.read(cx).editor_open);
        });
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().all(|item| item.label() != Some("Retry")),
        )
        .await;
    }
    crate::runtime_data::test_support::shutdown_test_host(&mut other_host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Mounts two projects and observes one submitted save across a switch."
)]
async fn submitted_routine_create_stays_in_its_original_project(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use hull_core::{
        CreateRoutineInput, MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition,
        RoutineId, RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use hull_runtime::{Runtime, RuntimeChange};
    use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let other = ProjectId::new();
    let seat = SeatId::new();
    let routine = RoutineId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let payload = executor.block_on(async {
        for (id, name) in [(project, "Original"), (other, "Other")] {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            runtime
                .create_project(id, name.into(), folder)
                .await
                .unwrap();
        }
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .author_routine_input(project, "Review the work".into())
            .await
            .unwrap()
    });
    let original = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Original",
    );
    let other_data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        other,
        "Other",
    );
    let seats = HashMap::from([(seat, ("Worker".into(), None))]);
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (data, seat_names) = (original.clone(), seats.clone());
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| super::RoutinesView::new(data, seat_names, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    wait_for_routine_view_idle(window, &view).await;
    let mut changes = runtime.subscribe_changes();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.submit_command(
                super::PendingCommand::Create(CreateRoutineInput {
                    scheduled_at: Timestamp::now(),
                    definition: RoutineDefinition {
                        id: routine,
                        revision: RoutineRevision::FIRST,
                        scope: Scope::of_project(project),
                        target: seat,
                        work: PinnedRoutineWork {
                            outcome: "Daily review".into(),
                            done_condition: "Done".into(),
                            payload,
                        },
                        recurrence: Recurrence::Daily {
                            at_local: jiff::civil::time(9, 0, 0, 0),
                            zone: ValidatedZone::parse("Etc/UTC").unwrap(),
                        },
                        enabled: true,
                        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                        paused_ranges: Vec::new(),
                        next_due: None,
                    },
                }),
                cx,
            );
            assert!(view.mutation_busy && view.editor_open);
            // Switch before yielding to the submitted command's detached task.
            view.set_target(other_data, Some(HashMap::new()), window, cx);
            assert!(!view.editor_open);
        });
    });
    executor.spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(changes.recv().await.unwrap(), RuntimeChange::Data { project: Some(id), .. } if id == project)
                    && runtime.routine(project, routine).await.unwrap().is_some()
                {
                    break;
                }
            }
        }).await.expect("submitted routine committed in the original project");
        assert!(runtime.list_routines(other, 0, 10).await.unwrap().routines.is_empty());
    }).await.unwrap();
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.state.rows.is_empty());
            assert!(!view.editor_open);
            view.set_target(original, Some(seats), window, cx);
        });
    });
    wait_for_routine_rows(window, &view, 1, Duration::from_secs(5)).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.rows[0].id, routine);
        assert!(!view.editor_open);
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().all(|item| item.label() != Some("Retry")),
    )
    .await;
}

#[test]
fn accepted_run_stays_queued_until_its_occurrence_is_projected() {
    use hull_core::{CommandId, OccurrenceId, ProjectId, RoutineId, TaskId, Timestamp};
    use hull_core::{RoutineLastRun, RoutineLastRunState};

    let project = ProjectId::new();
    let routine = RoutineId::new();
    let selection = super::ProjectSelection::new(project, CommandId::new());
    let occurrence = OccurrenceId::new();
    let accepted = Some(super::AcceptedRoutineRun {
        selection,
        routine,
        occurrence,
    });
    let last_run = RoutineLastRun {
        project,
        routine,
        occurrence: OccurrenceId::new(),
        task: TaskId::new(),
        state: RoutineLastRunState::Ok,
        at: Timestamp::now(),
    };

    assert!(super::accepted_run_is_queued(
        accepted, selection, routine, None
    ));
    assert!(super::accepted_run_is_queued(
        accepted,
        selection,
        routine,
        Some(last_run),
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        selection,
        routine,
        Some(RoutineLastRun {
            occurrence,
            ..last_run
        }),
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        super::ProjectSelection::new(ProjectId::new(), CommandId::new()),
        routine,
        None,
    ));
    assert!(!super::accepted_run_is_queued(
        accepted,
        selection,
        RoutineId::new(),
        None,
    ));
}

#[test]
fn run_now_is_blocked_while_a_command_or_accepted_run_is_pending() {
    assert_eq!(run_now_blocked_reason(false, false), None);
    assert!(run_now_blocked_reason(true, false).is_some());
    assert_eq!(
        run_now_blocked_reason(false, true),
        Some("A Run now request is already waiting for this routine.")
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Covers the real Runtime-backed routine list pagination path."
)]
async fn routine_paging_discards_stale_pages_and_retries_failed_continuation(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    use hull_core::CreateRoutineInput;
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision, Scope, SeatId, Timestamp, ValidatedZone,
    };
    use hull_runtime::Runtime;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("test runtime");
    executor
        .block_on(runtime.create_project(
            project,
            "Routine pagination test".to_owned(),
            root.path().to_owned(),
        ))
        .expect("test project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".to_owned(), "worker".to_owned()))
        .expect("test seat");
    let authored = executor
        .block_on(runtime.author_routine_input(project, "Complete the task".to_owned()))
        .expect("routine input is authored");
    let zone = ValidatedZone::parse("Etc/UTC").expect("test time zone is available");
    for index in 0..=crate::runtime_data::routines::ROUTINE_PAGE_SIZE {
        let definition = RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(project, None, None).expect("project scope"),
            target: seat,
            work: PinnedRoutineWork {
                outcome: format!("Routine {index}"),
                done_condition: "The result is recorded".to_owned(),
                payload: authored.clone(),
            },
            recurrence: Recurrence::Daily {
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: zone.clone(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        executor
            .block_on(runtime.create_routine(CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition,
            }))
            .expect("routine is created");
    }

    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Routine pagination test",
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted routines view");
    window.update(|window, cx| window.draw(cx).clear(cx));

    wait_for_routine_rows(
        window,
        &view,
        crate::runtime_data::routines::ROUTINE_PAGE_SIZE,
        std::time::Duration::from_secs(90),
    )
    .await;
    let old_page = std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
    let new_page = std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
    for (refresh_first, gate) in [(false, &old_page), (true, &new_page)] {
        if refresh_first {
            window.update(|_, cx| view.update(cx, super::RoutinesView::reload));
            wait_for_routine_rows(
                window,
                &view,
                crate::runtime_data::routines::ROUTINE_PAGE_SIZE,
                std::time::Duration::from_secs(30),
            )
            .await;
        }
        let scroll_position = window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.routine_load_gate = Some(gate.clone());
                if refresh_first {
                    view.load_more_routines(cx);
                }
            });
            window.draw(cx).clear(cx);
            view.read(cx).list_scroll.bounds().center()
        });
        if !refresh_first {
            window.simulate_event(gpui::ScrollWheelEvent {
                position: scroll_position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-100000.))),
                ..Default::default()
            });
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
        assert!(
            matches!(
                futures_util::future::select(
                    Box::pin(gate.0.notified()),
                    Box::pin(window.executor().timer(std::time::Duration::from_secs(30))),
                )
                .await,
                futures_util::future::Either::Left(_)
            ),
            "page two did not reach the response gate"
        );
    }
    old_page.1.notify_one();
    assert!(
        matches!(
            futures_util::future::select(
                Box::pin(old_page.0.notified()),
                Box::pin(window.executor().timer(std::time::Duration::from_secs(5))),
            )
            .await,
            futures_util::future::Either::Left(_)
        ),
        "old page two did not finish its update"
    );
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert_eq!(
            state.rows.len(),
            crate::runtime_data::routines::ROUTINE_PAGE_SIZE
        );
        assert_eq!(state.paging_state, RoutinePagingState::Loading);
    });
    new_page.1.notify_one();
    wait_for_routine_rows(
        window,
        &view,
        crate::runtime_data::routines::ROUTINE_PAGE_SIZE + 1,
        std::time::Duration::from_secs(30),
    )
    .await;

    window.update(|_, cx| view.update(cx, super::RoutinesView::reload));
    wait_for_routine_rows(
        window,
        &view,
        crate::runtime_data::routines::ROUTINE_PAGE_SIZE,
        std::time::Duration::from_secs(30),
    )
    .await;
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let (id, definition): (String, String) = database.query_row(
        "SELECT routine_id, definition_json FROM routines WHERE project_id=?1 ORDER BY deleted_at IS NOT NULL, updated_at DESC, routine_id LIMIT 1 OFFSET ?2",
        rusqlite::params![project.to_string(), i64::try_from(crate::runtime_data::routines::ROUTINE_PAGE_SIZE).unwrap()], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    database
        .execute(
            "UPDATE routines SET definition_json='{' WHERE routine_id=?1",
            [&id],
        )
        .unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.load_more_routines(cx)));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(30),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load more routines."))
        },
    )
    .await;
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert_eq!(
            state.rows.len(),
            crate::runtime_data::routines::ROUTINE_PAGE_SIZE,
            "a failed continuation retains loaded rows"
        );
        assert!(matches!(state.paging_state, RoutinePagingState::Error(_)));
    });
    let retained_card = window
        .debug_bounds("routine-card")
        .expect("last retained card");
    let list_viewport = window.update(|_, cx| view.read(cx).list_scroll.bounds());
    let shelf = window
        .debug_bounds("hull-toasts-flow-scroll")
        .expect("paging error shelf");
    assert!(
        retained_card.top() >= list_viewport.top()
            && retained_card.bottom() <= list_viewport.bottom(),
        "last retained routine is visible at the list bottom: {retained_card:?}, {list_viewport:?}"
    );
    assert!(
        shelf.bottom() + gpui::px(12.) <= retained_card.top()
            || shelf.top() >= retained_card.bottom() + gpui::px(12.),
        "paging failure shelf obscures the last retained routine: {shelf:?}, {retained_card:?}"
    );
    window.update(|window, cx| {
        for _ in 0..3 {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        }
        assert!(
            matches!(
                view.read(cx).state.paging_state,
                RoutinePagingState::Error(_)
            ),
            "scroll must not retry a failed page"
        );
    });
    database
        .execute(
            "UPDATE routines SET definition_json=?1 WHERE routine_id=?2",
            rusqlite::params![definition, id],
        )
        .unwrap();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .expect("paging toast Retry")
            .bounds()
            .center()
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    wait_for_routine_rows(
        window,
        &view,
        crate::runtime_data::routines::ROUTINE_PAGE_SIZE + 1,
        std::time::Duration::from_secs(30),
    )
    .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the first routine's mounted authoring and Store persistence path on a fresh Store."
)]
async fn creating_the_first_routine_on_a_fresh_store_finishes(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::collections::HashMap;

    use hull_core::{ProjectId, SeatId};
    use hull_runtime::Runtime;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("test runtime");
    executor
        .block_on(runtime.create_project(
            project,
            "Fresh routine test".to_owned(),
            root.path().to_owned(),
        ))
        .expect("test project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".to_owned(), "worker".to_owned()))
        .expect("test seat");

    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Fresh routine test",
    );
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.outcome_input.update(cx, |input, cx| {
                input.set_value("Daily check-in", window, cx);
            });
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Review the team's progress", window, cx);
            });
            view.time_input.update(cx, |input, cx| {
                input.set_value("09:00", window, cx);
            });
            view.frequency = Frequency::Daily;
            view.begin_save(window, cx);
        });
    });

    wait_for_routine_view_idle(window, &view).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.rows.len(), 1);
        assert_eq!(view.state.rows[0].work.outcome, "Daily check-in");
        assert!(view.pending_command.is_none());
        assert!(view.pending_author.is_none());
        assert!(view.mutation_error.is_none());
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a create and subsequent edit through the mounted editor."
)]
async fn changing_instruction_during_create_can_be_saved_to_the_same_routine(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use hull_core::{ProjectId, SeatId};
    use hull_runtime::Runtime;
    use std::collections::HashMap;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("test directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let artifact_root = root.path().join("artifacts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("runtime");
    executor
        .block_on(runtime.create_project(project, "Scratch".to_owned(), root.path().to_owned()))
        .expect("project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".to_owned(), "worker".to_owned()))
        .expect("seat");
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Scratch",
    );
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(None, window, cx);
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Daily check", window, cx));
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Original instruction", window, cx)
            });
            view.time_input
                .update(cx, |input, cx| input.set_value("09:00", window, cx));
            view.frequency = Frequency::Daily;
            view.begin_save(window, cx);
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Updated instruction", window, cx)
            });
        })
    });
    wait_for_routine_view_idle(window, &view).await;
    let routine = window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            view.editor_open,
            "newer instruction must remain available for explicit Save"
        );
        assert_eq!(
            view.instruction_input.read(cx).value(),
            "Updated instruction"
        );
        view.state.rows.first().expect("created routine").id
    });
    window.update(|window, cx| view.update(cx, |view, cx| view.begin_save(window, cx)));
    wait_for_routine_view_idle(window, &view).await;
    let saved = executor
        .block_on(runtime.routine(project, routine))
        .expect("lookup")
        .expect("same routine")
        .definition;
    assert_eq!(
        saved.revision,
        hull_core::RoutineRevision::FIRST
            .next()
            .expect("next revision")
    );
    let bytes = std::fs::read_to_string(artifact_root.join(saved.work.payload.path.as_str()))
        .expect("saved input");
    assert!(bytes.contains("Updated instruction"));
    let routines = executor
        .block_on(runtime.list_routines(project, 0, 10))
        .expect("routines");
    assert_eq!(routines.routines.len(), 1);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises verified instruction loading, editing and failure through the mounted editor."
)]
async fn editing_existing_routine_reads_verified_instruction_and_preserves_it_on_load_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{AppContext as _, Focusable as _};
    use hull_core::{
        CreateRoutineInput, MissedRunPolicy, PinnedRoutineWork, ProjectId, Recurrence,
        RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use hull_runtime::Runtime;
    use std::collections::HashMap;
    use std::{cell::RefCell, rc::Rc};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("test directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let routine = RoutineId::new();
    let artifact_root = root.path().join("artifacts");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("runtime");
    executor
        .block_on(runtime.create_project(project, "Scratch".into(), root.path().to_owned()))
        .expect("project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .expect("seat");
    let payload = executor
        .block_on(runtime.author_routine_input(project, "Original instruction".into()))
        .expect("authored input");
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).expect("scope"),
        target: seat,
        work: PinnedRoutineWork {
            outcome: "Daily check".into(),
            done_condition: "Done".into(),
            payload,
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC").expect("zone"),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    };
    executor
        .block_on(runtime.create_routine(CreateRoutineInput {
            scheduled_at: Timestamp::now(),
            definition: definition.clone(),
        }))
        .expect("created");
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Scratch",
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("view");
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_editor(Some(&definition), window, cx)
        })
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| view.instruction_load_task.is_none(),
    )
    .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(
                view.instruction_input.read(cx).value(),
                "Original instruction"
            );
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Updated instruction", window, cx)
            });
            view.begin_save(window, cx);
        })
    });
    wait_for_routine_view_idle(window, &view).await;
    let saved = executor
        .block_on(runtime.routine(project, routine))
        .expect("lookup")
        .expect("routine")
        .definition;
    assert_eq!(
        saved.revision,
        RoutineRevision::FIRST.next().expect("revision")
    );
    let input_path = artifact_root.join(saved.work.payload.path.as_str());
    let original = std::fs::read(&input_path).expect("saved input");
    assert!(String::from_utf8_lossy(&original).contains("Updated instruction"));

    std::fs::write(&input_path, "corrupt").expect("damage input to exercise verification");
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_editor(Some(&saved), window, cx))
    });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, _| view.instruction_load_task.is_none(),
    )
    .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.instruction_input.update(cx, |input, cx| {
                input.set_value("Must not overwrite", window, cx)
            });
            view.outcome_input
                .update(cx, |input, cx| input.set_value("Unsaved name", window, cx));
            assert!(view.editor_save_blocked());
            view.begin_save(window, cx);
        })
    });
    wait_for_routine_view_idle(window, &view).await;
    let after = executor
        .block_on(runtime.routine(project, routine))
        .expect("lookup")
        .expect("routine")
        .definition;
    assert_eq!(
        after.revision, saved.revision,
        "failed verification must not save a replacement instruction"
    );
    assert_eq!(after.work.payload, saved.work.payload);
    std::fs::write(&input_path, original).expect("restore input");
    window.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(900.0)));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t load routine instruction."))
        },
    )
    .await;
    window.update(|window, cx| {
        view.read(cx)
            .outcome_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        assert!(
            !view
                .read(cx)
                .instruction_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "the unloaded Work instruction must not receive focus"
        );
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true)),
            "Retry must be focused after one Tab"
        );
        use gpui::InputEvent as _;
        let position = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry") && item.focused() == Some(true))
            .unwrap()
            .bounds()
            .center();
        let modifiers = gpui::Modifiers::default();
        window.dispatch_event(
            gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let replacement = Rc::new(());
        view.update(cx, |view, _| {
            view.instruction_failure = Some(replacement.clone())
        });
        window.dispatch_event(
            gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(view.read(cx).instruction_load_task.is_none());
        assert!(
            view.read(cx)
                .instruction_failure
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, &replacement))
        );
        window.draw(cx).clear(cx);
    });
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke });
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(5),
        |view, cx| {
            view.instruction_loaded
                && view.instruction_input.read(cx).value() == "Updated instruction"
                && view.outcome_input.read(cx).value() == "Unsaved name"
                && view
                    .editing
                    .as_ref()
                    .is_some_and(|routine| routine.revision == saved.revision)
                && !view.editor_save_blocked()
        },
    )
    .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the real mounted Routines edit conflict through refresh and draft review."
)]
async fn mounted_stale_edit_refreshes_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    use hull_core::{CreateRoutineInput, EditRoutineInput};
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition, RoutineId,
        RoutineRevision, Scope, SeatId, ValidatedZone,
    };
    use hull_runtime::Runtime;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("test runtime");
    executor
        .block_on(runtime.create_project(
            project,
            "Routine conflict test".to_owned(),
            root.path().to_owned(),
        ))
        .expect("test project");
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".to_owned(), "worker".to_owned()))
        .expect("test seat");
    let authored = executor
        .block_on(runtime.author_routine_input(project, "Complete the task".to_owned()))
        .expect("routine input is authored");
    let now = Timestamp::now();
    let zone = ValidatedZone::parse("Etc/UTC").expect("test time zone is available");
    let routine = RoutineId::new();
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).expect("project scope"),
        target: seat,
        work: PinnedRoutineWork {
            outcome: "Original routine".to_owned(),
            done_condition: "The result is recorded".to_owned(),
            payload: authored,
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: zone.clone(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    };
    executor
        .block_on(runtime.create_routine(CreateRoutineInput {
            scheduled_at: now,
            definition: definition.clone(),
        }))
        .expect("routine is created");
    let mut current = definition.clone();
    current.revision = RoutineRevision::FIRST.next().expect("next revision");
    current.work.outcome = "Concurrent update".to_owned();
    current.recurrence = Recurrence::Weekly {
        weekdays: vec![jiff::civil::Weekday::Tuesday],
        at_local: jiff::civil::time(9, 0, 0, 0),
        zone,
    };
    executor
        .block_on(runtime.edit_routine(EditRoutineInput {
            routine,
            expected_revision: RoutineRevision::FIRST,
            scheduled_at: Timestamp::now(),
            definition: current,
        }))
        .expect("another surface updates the routine");

    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Routine conflict test",
    );
    let slot = Rc::new(RefCell::new(None));
    let capture = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, ("Worker".to_owned(), None))]),
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.update(|window, cx| window.draw(cx).clear(cx));
    wait_for_routine_view_idle(window, &view).await;

    let mut draft_definition = definition.clone();
    draft_definition.revision = RoutineRevision::FIRST.next().expect("next revision");
    draft_definition.work.outcome = "My unsaved draft".to_owned();
    let routine_load_gate =
        std::sync::Arc::new((tokio::sync::Notify::new(), tokio::sync::Notify::new()));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.routine_load_gate = Some(routine_load_gate.clone());
            view.editing = Some(definition);
            view.selected_target = Some(seat);
            view.frequency = Frequency::Daily;
            view.frequency_change = FrequencyChange::Unchanged;
            view.outcome_input.update(cx, |input, cx| {
                input.set_value("My unsaved draft", window, cx);
            });
            view.editor_open = false;
            view.submit_command(
                super::PendingCommand::Edit(EditRoutineInput {
                    routine,
                    expected_revision: RoutineRevision::FIRST,
                    scheduled_at: Timestamp::now(),
                    definition: draft_definition,
                }),
                cx,
            );
        });
    });
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(
                Box::pin(routine_load_gate.0.notified()),
                Box::pin(timeout)
            )
            .await,
            futures_util::future::Either::Left(_)
        ),
        "routine refresh did not reach the interleaving gate"
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_editor(None, window, cx));
    });
    routine_load_gate.1.notify_one();
    wait_for_routine_view_idle(window, &view).await;
    window.update(|window, cx| window.draw(cx).clear(cx));

    let refreshed = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.revision_conflict,
            view.pending_command.is_none(),
            view.editing.as_ref().map(|item| item.revision),
            view.state.rows.first().map(|item| item.revision),
            view.outcome_input.read(cx).value().to_string(),
            view.edit_base_state == super::EditBaseState::Stale,
            view.mutation_error.clone(),
            view.mutation_busy,
        )
    });
    assert_eq!(
        refreshed,
        (
            Some(super::RevisionConflictNotice {
                stage: super::RevisionConflictStage::Refreshed,
                edited_routine: Some(routine),
                edit_rebased: true,
            }),
            true,
            None,
            Some(RoutineRevision::FIRST.next().expect("next revision")),
            String::new(),
            false,
            None,
            false,
        )
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.begin_save(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let replaced = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.editing.is_none(),
            view.outcome_input.read(cx).value().to_string(),
            view.conflict_draft.as_ref().map(|draft| draft.editing.id),
            view.pending_author.is_none(),
            view.editor_error,
        )
    });
    assert_eq!(
        replaced,
        (
            true,
            String::new(),
            Some(routine),
            true,
            Some("Review or discard the preserved draft before saving another routine."),
        )
    );
    let stale_pause = window.update(|_, cx| {
        view.read(cx)
            .state
            .rows
            .first()
            .cloned()
            .expect("refreshed routine is present")
    });
    let mut later_revision = stale_pause.clone();
    later_revision.revision = stale_pause.revision.next().expect("third revision");
    later_revision.work.outcome = "Latest concurrent update".to_owned();
    executor
        .block_on(runtime.edit_routine(EditRoutineInput {
            routine,
            expected_revision: stale_pause.revision,
            scheduled_at: Timestamp::now(),
            definition: later_revision,
        }))
        .expect("another surface advances the routine again");
    window.update(|_, cx| {
        view.update(cx, |view, cx| view.pause_or_resume(&stale_pause, cx));
    });
    wait_for_routine_view_idle(window, &view).await;
    let still_preserved = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.revision_conflict,
            view.conflict_draft
                .as_ref()
                .map(|draft| draft.editing.revision),
            view.conflict_draft
                .as_ref()
                .map(|draft| draft.title.clone()),
            view.editing.is_none(),
        )
    });
    assert_eq!(
        still_preserved,
        (
            Some(super::RevisionConflictNotice {
                stage: super::RevisionConflictStage::Refreshed,
                edited_routine: Some(routine),
                edit_rebased: true,
            }),
            Some(
                RoutineRevision::FIRST
                    .next()
                    .expect("second revision")
                    .next()
                    .expect("third revision")
            ),
            Some("My unsaved draft".to_owned()),
            true,
        )
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.close_editor(window, cx));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.review_conflict_draft(window, cx));
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Save") && item.visible()),
            "Review draft must mount the editor dialog"
        );
    });
    let restored = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.editor_open,
            view.editing.as_ref().map(|item| item.id),
            view.editing.as_ref().map(|item| item.work.outcome.clone()),
            view.outcome_input.read(cx).value().to_string(),
            view.selected_target,
            view.frequency,
            view.frequency_change,
            view.edit_base_state,
        )
    });
    assert_eq!(
        restored,
        (
            true,
            Some(routine),
            Some("Latest concurrent update".to_owned()),
            "My unsaved draft".to_owned(),
            Some(seat),
            Frequency::Weekly(jiff::civil::Weekday::Tuesday),
            FrequencyChange::Unchanged,
            super::EditBaseState::Current,
        )
    );
    assert!(window.update(|_, cx| view.read(cx).editor_open));
    window.update(|_, cx| {
        let mut draft = view.update(cx, |view, cx| view.conflict_draft_snapshot(cx).unwrap());
        draft.editing.recurrence = Recurrence::OneOff {
            at: Timestamp::now(),
        };
        draft.frequency = Frequency::Once;
        let date = super::Date::Single(Some("2099-01-31".parse().unwrap()));
        draft.date = date;
        let concurrent = Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC").unwrap(),
        };
        super::reconcile_unmodified_schedule(&mut draft, &concurrent);
        assert_eq!(draft.frequency, Frequency::Once);
        assert_eq!(draft.date, date);
    });
}

#[test]
fn clock_input_accepts_only_hours_and_minutes_in_range() {
    assert_eq!(parse_clock("09:05"), Some((9, 5)));
    assert_eq!(parse_clock("0:0"), Some((0, 0)));
    assert_eq!(parse_clock("24:00"), None);
    assert_eq!(parse_clock("12:60"), None);
    assert_eq!(parse_clock("noon"), None);
}

#[test]
fn untouched_weekly_edits_preserve_custom_days_and_named_zone() {
    let zone = hull_core::ValidatedZone::parse("America/Los_Angeles").unwrap();
    let day = jiff::civil::Weekday::Tuesday;
    let original = Recurrence::Weekly {
        weekdays: vec![day, jiff::civil::Weekday::Thursday],
        at_local: jiff::civil::time(9, 0, 30, 123_456_789),
        zone: zone.clone(),
    };
    assert_eq!(
        recurring_schedule(
            Some(&original),
            Frequency::Weekly(day),
            FrequencyChange::Unchanged,
            9,
            0
        ),
        Ok(original.clone())
    );
    assert_eq!(
        recurring_schedule(
            Some(&original),
            Frequency::Weekly(day),
            FrequencyChange::Unchanged,
            10,
            30
        ),
        Ok(Recurrence::Weekly {
            weekdays: vec![day, jiff::civil::Weekday::Thursday],
            at_local: jiff::civil::time(10, 30, 0, 0),
            zone,
        })
    );
}

#[test]
fn one_off_schedule_edits_calendar_date_and_preserves_the_unchanged_instant() {
    let zone = jiff::tz::TimeZone::UTC;
    let original = Recurrence::OneOff {
        at: Timestamp::from_utc("2027-01-02T09:00:30Z".parse().unwrap()).unwrap(),
    };
    let time = jiff::civil::time(9, 0, 0, 0);
    assert_eq!(
        one_off_schedule(Some(&original), jiff::civil::date(2027, 1, 2), time, &zone),
        Ok(original.clone())
    );
    assert_eq!(
        one_off_schedule(Some(&original), jiff::civil::date(2027, 1, 4), time, &zone),
        Ok(Recurrence::OneOff {
            at: Timestamp::from_utc("2027-01-04T09:00:00Z".parse().unwrap()).unwrap(),
        })
    );
}

#[test]
fn one_off_schedule_rejects_dst_gaps_and_uses_the_earlier_fold() {
    let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
    let time = jiff::civil::time(2, 30, 0, 0);
    assert!(one_off_schedule(None, jiff::civil::date(2027, 3, 14), time, &zone).is_err());
    assert_eq!(
        one_off_schedule(
            None,
            jiff::civil::date(2027, 11, 7),
            jiff::civil::time(1, 30, 0, 0),
            &zone
        ),
        Ok(Recurrence::OneOff {
            at: Timestamp::from_utc("2027-11-07T05:30:00Z".parse().unwrap()).unwrap(),
        })
    );
}

#[test]
fn declared_result_pages_require_matching_bindings_and_preserve_exact_text() {
    let project = hull_core::ProjectId::new();
    let routine = hull_core::RoutineId::new();
    let occurrence = hull_core::OccurrenceId::new();
    let task = hull_core::TaskId::new();
    let last_run = hull_core::RoutineLastRun {
        project,
        routine,
        occurrence,
        task,
        state: hull_core::RoutineLastRunState::Failed,
        at: Timestamp::now(),
    };
    let page = |page_project, page_task, source_task, text: &str| hull_core::WorkOutcomePage {
        project: page_project,
        task: page_task,
        source_task,
        kind: hull_core::WorkOutcomeKind::Completion,
        outcome_revision: 3,
        text: text.to_owned(),
        text_offset: 0,
        total_text_bytes: text.len() as u64,
        text_has_more: false,
        evidence: Vec::new(),
        evidence_offset: 0,
        total_evidence: 0,
        evidence_has_more: false,
        next_cursor: None,
    };
    let value = |page: Option<hull_core::WorkOutcomePage>| {
        super::declared_result_value(project, routine, last_run, page.as_ref())
    };

    assert_eq!(
        value(Some(page(project, task, task, "saved"))),
        super::DeclaredResultValue::Text("saved".to_owned())
    );
    assert_eq!(value(None), super::DeclaredResultValue::NoDeclaration);
    assert_eq!(
        value(Some(page(project, task, hull_core::TaskId::new(), "newer"))),
        super::DeclaredResultValue::DifferentSource
    );
    assert_eq!(
        value(Some(page(project, task, task, "newer run"))),
        super::DeclaredResultValue::Text("newer run".to_owned())
    );
    assert_eq!(
        value(Some(page(
            hull_core::ProjectId::new(),
            task,
            task,
            "wrong project"
        ))),
        super::DeclaredResultValue::BindingMismatch
    );
    assert_eq!(
        super::declared_result_value(project, hull_core::RoutineId::new(), last_run, None,),
        super::DeclaredResultValue::BindingMismatch
    );
    assert_eq!(
        value(Some(page(
            project,
            hull_core::TaskId::new(),
            task,
            "wrong task"
        ))),
        super::DeclaredResultValue::BindingMismatch
    );
    let long_text = "x".repeat(2_000);
    assert_eq!(
        value(Some(page(project, task, task, &long_text))),
        super::DeclaredResultValue::Text(long_text)
    );
}
