use super::*;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the mounted group, read-only detail, and collapse together."
)]
async fn handling_group_is_collapsed_and_its_questions_cannot_be_answered(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("test host");
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let project = data.project();
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.run_until_parked();
    let decision = window.update(|window, cx| {
        let decision = view.update(cx, |view, _| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope =
                hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
            snapshot.request.question = "A question handled by the team".into();
            let decision = snapshot.request.id;
            view.state.status = InboxStatus::Ready;
            let (mut waiting, _) = crate::decisions::test_support::fixture();
            waiting.request.scope =
                hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
            view.state.selected = Some(waiting.request.id);
            view.state.rows = vec![waiting];
            view.state.handling_rows = vec![snapshot];
            view.state.handling_count = Some(1);
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(3);
            assert!(!view.state.handling_expanded);
            decision
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Hull is handling 1, collapsed"))
        );
        window.blur(cx);
        window.focus_next(cx);
        decision
    });
    let mut reached_group = false;
    for _ in 0..8 {
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Hull is handling 1, collapsed")
                        && snapshot.focused() == Some(true)
                })
        });
        if focused {
            reached_group = true;
            break;
        }
        window.simulate_keystrokes("tab");
    }
    assert!(reached_group, "group is reachable by Tab");
    let enter = gpui::Keystroke::parse("enter").expect("Enter parses");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let state = view.read(cx);
        assert!(state.state.handling_expanded);
        assert!(
            state
                .state
                .visible_rows()
                .any(|row| row.request.id == decision)
        );
        assert!(
            state.focus_handle.contains_focused(window, cx),
            "group focus remains in Inbox"
        );
    });
    let row = window
        .debug_bounds("inbox-handling-row")
        .expect("handling row");
    window.simulate_click(row.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            assert!(view.state.handling_expanded);
            assert_eq!(view.state.selected, Some(decision));
            assert!(!view.state.can_answer());
        });
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Answer"))
        );
    });
    let expanded_toggle = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Hull is handling 1, expanded"))
            .expect("expanded handling group")
            .bounds()
    });
    window.simulate_click(expanded_toggle.center(), gpui::Modifiers::default());
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(!view.state.handling_expanded);
            assert!(view.state.selected.is_none());
            assert_eq!(
                view.state.inbox_count,
                crate::decisions::InboxCountState::Ready(3)
            );
        });
    });
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            view.state.handling_count = Some(0);
            view.state.handling_load.error = false;
        });
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter_map(|snapshot| snapshot.label())
                .any(|label| label.starts_with("Hull is handling"))
        );
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    let cursor = DecisionId::new();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state.handling_next = Some(cursor);
            view.load_more_handling(cx);
        })
    });
    window
        .condition(&view, |view, _| view.state.handling_load.error)
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Couldn’t load more questions.")
                    && item.bounds().top() >= gpui::px(0.)
                    && item.bounds().bottom() <= gpui::px(900.)
            })
        },
    )
    .await;
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert_eq!(view.read(cx).state.handling_next, Some(cursor));
        assert!(window.has_toast1::<DecisionsView>("Couldn’t load more questions.", cx));
        view.update(cx, |view, cx| {
            view.state.handling_count = Some(1);
            view.state.handling_expanded = true;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>("Couldn’t load more questions.", cx));
        assert_eq!(view.read(cx).state.handling_next, Some(cursor));
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.visible() && item.label() == Some("Couldn’t load more questions.")));
        assert!(items.iter().any(|item| item.visible() && item.label() == Some("Retry")));
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real later page across two projects through the mounted Inbox."
)]
async fn later_handling_page_loads_requester_names_for_new_projects(cx: &mut gpui::TestAppContext) {
    use hull_core::{Actor, Scope};
    use hull_runtime::{Runtime, testing::seed_inbox_questions};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("scratch data");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let first_project = ProjectId::new();
    let later_project = ProjectId::new();
    let first_seat = SeatId::new();
    let later_seat = SeatId::new();
    let project_roots = [first_project, later_project].map(|project| {
        let path = root.path().join(project.as_uuid().to_string());
        std::fs::create_dir_all(&path).expect("project root exists");
        path.canonicalize().expect("scratch root")
    });
    let requests = [
        (first_project, first_seat, 100),
        (later_project, later_seat, 1),
    ]
    .into_iter()
    .flat_map(|(project, seat, count)| {
        (0..count).map(move |_| {
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
            snapshot.request.origin.requester = seat;
            snapshot.request.route[0].holder = Actor::Seat(seat);
            snapshot.request
        })
    });
    seed_inbox_questions(
        &root,
        &[
            (first_project, "First worker", &project_roots[0]),
            (later_project, "Later worker", &project_roots[1]),
        ],
        &[
            (first_project, first_seat, "First worker"),
            (later_project, later_seat, "Later worker"),
        ],
        requests,
        false,
    )
    .expect("seed seat-held questions");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("runtime");
    executor
        .block_on(runtime.pin_project_roots())
        .expect("pin scratch project roots");
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        first_project,
        "First project",
    );
    let page = executor
        .block_on(data.load_inbox(
            CommandId::new(),
            vec![first_project, later_project],
            DecisionInboxFilter::InProgressElsewhere,
            None,
        ))
        .result
        .expect("first page");
    assert_eq!(page.decisions.len(), 100);
    assert!(
        page.decisions
            .iter()
            .all(|row| row.request.scope.project() == Some(first_project))
    );
    let cursor = page.next_after_id.expect("next page");
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window.run_until_parked();
    let group_position = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.state.authorized_projects = vec![first_project, later_project];
            view.state.status = InboxStatus::Ready;
            view.state.next = None;
            view.state.handling_count = Some(101);
            view.state.handling_expanded = true;
            view.state.handling_rows = page.decisions;
            view.state.handling_next = Some(cursor);
            view.state.filter = InboxTab::Answered;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            assert!(!view.state.handling_load.loading);
            assert_eq!(view.state.handling_next, Some(cursor));
            assert_eq!(view.state.handling_rows.len(), 100);
            view.state.filter = InboxTab::NeedsYou;
            view.state.handling_expanded = false;
            cx.notify();
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Hull is handling 101, collapsed"))
            .expect("handling group")
            .bounds()
            .center()
    });
    window.simulate_click(group_position, gpui::Modifiers::default());
    let scroll_position = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(view.read(cx).state.handling_expanded);
        view.read(cx).list_scroll.bounds().center()
    });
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
    window
        .condition(&view, |view, _| {
            !view.state.handling_load.loading && view.state.handling_next.is_none()
        })
        .await;
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert!(!state.handling_load.error);
        assert!(
            state
                .handling_rows
                .iter()
                .any(|row| row.request.scope.project() == Some(later_project))
        );
        assert_eq!(
            state
                .seat_names
                .get(&(later_project, later_seat))
                .map(|(name, _)| name.as_str()),
            Some("Later worker")
        );
    });
}
