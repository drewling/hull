use super::*;

#[gpui::test]
async fn linked_question_opens_its_matching_tab_in_wide_and_compact_inbox(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    use hull_runtime::ShutdownMode;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let waiting = test_support::ask_routed_question(&data).answer.decision;
    let answer = test_support::ask_routed_question(&data);
    let answered = answer.answer.decision;
    executor.block_on(data.answer_decision(answer)).unwrap();

    for width in [1280., 820.] {
        let view_data = data.clone();
        let (view, window) = cx.add_window_view(move |window, cx| {
            DecisionsView::new(&view_data, DecisionInboxFilter::WaitingOnYou, window, cx)
        });
        window.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.)));
        window
            .condition(&view, |view, _| has_row(view, waiting))
            .await;

        for (tab, decision, opposite) in [
            (InboxTab::Answered, answered, waiting),
            (InboxTab::NeedsYou, waiting, answered),
        ] {
            window.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.focus(window, cx);
                    view.open_decision(Some(project), decision, window, cx);
                });
            });
            window
                .condition(&view, |view, _| {
                    view.state.filter == tab
                        && view.detail_visible
                        && selected_is(view, decision)
                        && has_row(view, decision)
                        && !has_row(view, opposite)
                })
                .await;
        }
    }
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn answered_history_keeps_retry_when_answer_record_cannot_be_read(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let clock = test_cx.executor();
    let (root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let input = test_support::ask_routed_question(&data);
    let decision = input.answer.decision;
    let expected = input.answer.payload.clone();
    executor.block_on(data.answer_decision(input)).unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let original: String = connection
        .query_row(
            "SELECT answer_command_json FROM decisions WHERE decision_id=?1",
            [decision.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute(
            "UPDATE decisions SET answer_command_json='{}' WHERE decision_id=?1",
            [decision.to_string()],
        )
        .unwrap();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::Answered, window, cx));
        *mounted.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| {
            !view.history.is_empty() && view.detail_read_error.is_some()
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.recorded_answer.is_none());
        assert!(view.history.iter().any(|line| line.starts_with("Answered")));
    });
    let (retry, dismiss) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let retry = items
            .iter()
            .find(|item| item.label() == Some("Retry"))
            .unwrap()
            .bounds();
        let dismiss = items
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds();
        (retry, dismiss)
    });
    window.simulate_click(dismiss.center(), gpui::Modifiers::default());
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(view.read(cx).detail_read_dismissed);
        assert!(
            view.read(cx).detail_read_error.is_some(),
            "dismissed stale Retry must not read"
        );
        window.draw(cx).clear(cx);
    });
    connection
        .execute(
            "UPDATE decisions SET answer_command_json=?2 WHERE decision_id=?1",
            rusqlite::params![decision.to_string(), original],
        )
        .unwrap();
    let retry = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Retry loading"))
            .expect("dismissed failure retains read-only recovery")
            .bounds()
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.recorded_answer
                .as_ref()
                .is_some_and(|(id, _)| *id == decision)
                && view.detail_read_error.is_none()
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).recorded_answer.as_ref().unwrap().1.payload,
            expected
        );
        view.update(cx, |view, cx| {
            assert!(
                view.detail_visible,
                "wide Inbox keeps the detail pane visible"
            );
            view.set_detail_read_error("Couldn’t load the answer.", cx);
        });
    });
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(
            !window.toasts(cx).is_empty(),
            "detail failure has a visible toast"
        );
        view.update(cx, |view, cx| {
            let request = view.state.begin_load(view.state.filter);
            assert!(view.state.finish_load(
                request,
                Ok(hull_core::DecisionInboxPage {
                    decisions: Vec::new(),
                    next_after_id: None,
                }),
                false,
                false
            ));
            assert!(view.state.selected.is_none());
            view.refresh_history(cx);
            assert!(
                view.detail_read_error.is_none(),
                "removed selection clears its error"
            );
        });
    });
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(
            window.toasts(cx).is_empty(),
            "removed selection dismisses its toast"
        );
        view.update(cx, |view, cx| {
            assert!(view.state.begin_direct_detail(decision));
            view.direct_decision_target = Some((None, decision));
            view.set_detail_read_error("Couldn’t load the question.", cx);
            view.refresh_history(cx);
            assert!(
                view.detail_read_error.is_some(),
                "a still-selected direct target retains its read error"
            );
        });
    });
    drop(connection);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn busy_next_page_keeps_loaded_question_answerable_but_full_refresh_does_not(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let decision = test_support::ask_routed_question(&data).answer.decision;
    let view_data = data.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&view_data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window
        .condition(&view, |view, _| has_row(view, decision))
        .await;
    let cursor = DecisionId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(decision, true, window, cx);
            view.state.next = Some(cursor);
            assert!(view.state.can_answer());
        });
    });
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            let request = view.state.begin_load(view.state.filter);
            assert!(
                view.state
                    .finish_load(request, Err("busy".into()), true, true)
            );
            assert!(has_row(view, decision));
            assert_eq!(view.state.selected, Some(decision));
            assert_eq!(view.state.next, Some(cursor));
            assert!(view.state.can_answer());
            let request = view.state.begin_load(view.state.filter);
            assert!(
                view.state
                    .finish_load(request, Err("busy".into()), false, false)
            );
            assert!(has_row(view, decision));
            assert!(!view.state.can_answer());
            let request = view.state.begin_load(view.state.filter);
            assert!(
                view.state
                    .finish_load(request, Err("busy".into()), true, false)
            );
            assert!(!view.state.can_answer());
        });
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("stop Runtime");
}

#[gpui::test]
fn switching_questions_keeps_their_drafts_and_cancels_recording(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::ProjectId;
    use hull_runtime::{DecisionInboxFilter, Runtime};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("draft directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("draft executor");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("draft runtime");
    let project = ProjectId::new();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Draft review");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    let (first_id, second_id, microphone) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (dictation, microphone) =
                crate::dictation::tests::recording_fixture(view.editor.clone(), window, cx);
            view.dictation = dictation;
            let (mut first, _) = crate::decisions::test_support::fixture();
            let (mut second, _) = crate::decisions::test_support::fixture();
            first.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).expect("question scope"),
            );
            second.request.scope = first.request.scope;
            let (first_id, second_id) = (first.request.id, second.request.id);
            view.state.rows = vec![first, second];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.select(second_id, true, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
            (first_id, second_id, microphone)
        })
    });
    window.simulate_input("Second answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(first_id, true, window, cx);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_input("First answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.dictation
                .update(cx, |dictation, cx| dictation.begin(cx));
            assert!(*microphone.capturing.borrow());
            view.row_focus_handle.focus(window, cx);
        });
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(second_id, true, window, cx);
            assert!(!*microphone.capturing.borrow());
            view.dictation
                .update(cx, |dictation, cx| dictation.stop(cx));
            assert_eq!(view.state.selected, Some(second_id));
            assert_eq!(view.editor_decision, Some(second_id));
            assert_eq!(view.editor.read(cx).value(), "Second answer");
            assert_eq!(view.state.draft, "Second answer");
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.row_focus_handle.focus(window, cx));
        window.draw(cx).clear(cx);
    });
    window.simulate_keystrokes("h");
    assert_eq!(
        window.update(|_, cx| view.read(cx).state.selected),
        Some(second_id)
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx)
        });
    });
    window.simulate_keystrokes("secondary-a");
    window.simulate_input("Second answer edited");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select(first_id, true, window, cx);
            assert_eq!(view.editor.read(cx).value(), "First answer");
            view.select(second_id, true, window, cx);
            assert_eq!(view.state.draft, "Second answer edited");
        });
    });
}
