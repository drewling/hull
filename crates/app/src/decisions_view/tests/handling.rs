use super::*;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the mounted group, read-only detail, and collapse together."
)]
fn handling_group_is_collapsed_and_its_questions_cannot_be_answered(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("test data directory");
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("inbox.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let project = ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Handling test",
    );
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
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
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            assert!(!view.state.handling_expanded);
            assert!(view.state.selected.is_none());
            assert_eq!(
                view.state.inbox_count,
                crate::decisions::InboxCountState::Ready(3)
            );
            view.state.handling_count = None;
            view.state.handling_error = true;
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("Could not load team questions."))
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            view.state.handling_count = Some(0);
            view.state.handling_error = false;
        });
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter_map(|snapshot| snapshot.label())
                .any(|label| label.starts_with("Hull is handling"))
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real later page across two projects through the mounted Inbox."
)]
async fn later_handling_page_loads_requester_names_for_new_projects(cx: &mut gpui::TestAppContext) {
    use hull_core::{Actor, Scope};
    use hull_runtime::{CreateDecisionInput, Runtime, Store};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("scratch data");
    let store = Store::open(root.path().join("inbox.sqlite")).expect("store");
    let runtime = Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![])
        .expect("runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let first_project = ProjectId::new();
    let later_project = ProjectId::new();
    let first_seat = SeatId::new();
    let later_seat = SeatId::new();
    for (project, seat, name) in [
        (first_project, first_seat, "First worker"),
        (later_project, later_seat, "Later worker"),
    ] {
        let project_root = root.path().join(project.as_uuid().to_string());
        std::fs::create_dir_all(&project_root).expect("project root exists");
        executor
            .block_on(runtime.create_project(CommandId::new(), project, name.into(), project_root))
            .expect("project");
        executor
            .block_on(runtime.create_seat(
                CommandId::new(),
                project,
                seat,
                name.into(),
                "worker".into(),
            ))
            .expect("seat");
    }
    for (project, seat, count) in [
        (first_project, first_seat, 100),
        (later_project, later_seat, 1),
    ] {
        for _ in 0..count {
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
            snapshot.request.origin.requester = seat;
            snapshot.request.route[0].holder = Actor::Seat(seat);
            store
                .create_decision(CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(seat),
                    owner: seat,
                    request: snapshot.request,
                })
                .expect("decision");
        }
    }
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
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.state.authorized_projects = vec![first_project, later_project];
            view.state.handling_rows = page.decisions;
            view.state.handling_next = Some(cursor);
            view.load_more_handling(cx);
        })
    });
    window
        .condition(&view, |view, _| !view.state.handling_loading)
        .await;
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert!(!state.handling_error);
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
                .map(String::as_str),
            Some("Later worker")
        );
    });
}
