use super::*;

#[test]
fn briefing_project_destination_requires_a_matching_list_entry() {
    let visible_project = ProjectId::new();
    let projects = vec![ProjectListItem {
        id: visible_project,
        name: "Visible project".to_owned(),
        root: "/project".into(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
    }];

    assert_eq!(
        rendering::project_named(visible_project, &projects).map(|project| project.name.as_str()),
        Some("Visible project")
    );
    assert!(rendering::project_named(ProjectId::new(), &projects).is_none());
}

#[test]
fn return_intent_matches_only_the_exact_ended_interval() {
    let id = AwayIntervalId::new();
    let state = AwayView {
        open_on_return: Some(id),
        ..AwayView::default()
    };
    let interval = |id, ended: bool| AwayInterval {
        id,
        policy_revision: hull_core::AwayPolicyRevision::FIRST,
        started_at: hull_core::Timestamp::now(),
        ended: ended.then(|| hull_core::AwayIntervalEnd {
            returned_at: hull_core::Timestamp::now(),
            policy_revision: hull_core::AwayPolicyRevision::FIRST,
        }),
    };

    assert!(state.matches_return(&interval(id, true)));
    assert!(!state.matches_return(&interval(AwayIntervalId::new(), true)));
    assert!(!state.matches_return(&interval(id, false)));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises real Runtime-backed Away page loading, failure, and Retry actions."
)]
async fn away_briefing_load_more_retries_the_same_page_and_appends_once(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui::AppContext as _;
    use hull_runtime::HostProviderRouteSettings;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("Away pagination scratch");
    let project = ProjectId::new();
    let (runtime, store) = crate::runtime_data::test_support::runtime_with_test_store(root.path());
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.create_project(
            project,
            "Away pagination".to_owned(),
            root.path().to_owned(),
        ))
        .expect("project");
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Reviewer".to_owned(), "worker".to_owned()))
        .expect("seat");
    let initial = executor
        .block_on(runtime.away_policy())
        .expect("Away policy");
    let interval = AwayIntervalId::new();
    executor
        .block_on(runtime.set_presence(hull_core::SetPresenceInput {
            command_id: hull_core::CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: initial.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
        }))
        .expect("start Away interval");
    crate::runtime_data::test_support::seed_away_decisions(&store, project, seat, 102);
    let away = executor
        .block_on(runtime.away_policy())
        .expect("Away policy");
    executor
        .block_on(runtime.set_presence(hull_core::SetPresenceInput {
            command_id: hull_core::CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: away.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }))
        .expect("return from Away");

    let data = crate::runtime_data::RuntimeHostData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        HostProviderRouteSettings::default(),
    );
    let away_view = Rc::new(RefCell::new(None));
    let (_root_view, window) = test_cx.add_window_view({
        let away_view = away_view.clone();
        move |window, cx| {
            let view = cx.new(|_| AwayView::default());
            view.update(cx, |view, cx| view.connect(data, true, cx));
            *away_view.borrow_mut() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        }
    });
    let view = away_view.borrow().clone().expect("mounted Away view");
    window.update(|window, cx| window.draw(cx).clear(cx));
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        Duration::from_secs(90),
        |view, _| view.context.is_some() && !view.briefing_loading,
    )
    .await;
    let cursor = window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.items.len(), 100);
        view.next_cursor.clone().expect("second page cursor")
    });

    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.next_cursor = Some("invalid cursor".to_owned())
        });
    });
    scroll_away_to_bottom(window);
    click_away_action(window, "Load more");
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        Duration::from_secs(30),
        |view, _| view.briefing_more_failed && !view.briefing_more_loading,
    )
    .await;
    assert_eq!(window.update(|_, cx| view.read(cx).items.len()), 100);

    window.update(|_, cx| {
        view.update(cx, |view, _| view.next_cursor = Some(cursor));
    });
    scroll_away_to_bottom(window);
    click_away_action(window, "Retry");
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        Duration::from_secs(30),
        |view, _| {
            view.items.len() == 102 && view.next_cursor.is_none() && !view.briefing_more_loading
        },
    )
    .await;
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let (ids, first_new_button) = window.update(|_, cx| {
        let items = &view.read(cx).items;
        let first_new_button = "away-briefing-load-more".to_owned();
        (
            items
                .iter()
                .map(|item| item.id.clone())
                .collect::<std::collections::HashSet<_>>(),
            first_new_button,
        )
    });
    assert_eq!(ids.len(), 102);
    let focused_first_new_action = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                format!("{:?}", snapshot.path()).contains(&first_new_button)
                    && snapshot.label() == Some("Open decision")
            })
            .is_some_and(|snapshot| snapshot.focused() == Some(true))
    });
    assert!(
        focused_first_new_action,
        "first appended action {first_new_button:?} was not focused"
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .expect("Runtime drains");
}

const AWAY_SCROLL_TEST_X: f32 = 640.0;
const AWAY_SCROLL_TEST_Y: f32 = 400.0;
const AWAY_SCROLL_TEST_START: f32 = 0.0;
const AWAY_SCROLL_TEST_DISTANCE: f32 = -20_000.0;

fn scroll_away_to_bottom(window: &mut gpui::VisualTestContext) {
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(AWAY_SCROLL_TEST_X), gpui::px(AWAY_SCROLL_TEST_Y)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(
            gpui::px(AWAY_SCROLL_TEST_START),
            gpui::px(AWAY_SCROLL_TEST_DISTANCE),
        )),
        ..Default::default()
    });
}

fn click_away_action(window: &mut gpui::VisualTestContext, label: &str) {
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| snapshot.label() == Some(label) && snapshot.visible())
            .unwrap_or_else(|| panic!("visible Away action {label:?}"))
            .bounds()
    });
    window.simulate_click(bounds.center(), gpui::Modifiers::default());
}
