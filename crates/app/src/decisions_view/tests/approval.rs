use super::*;

#[gpui::test]
fn long_answer_choice_grows_without_changing_short_choice_height(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_path_buf()).unwrap();
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let project = data.project();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let target = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *target.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope = hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
            snapshot.request.response_options[0].label = "Wait for the final cost estimate and ask the team to review the rollout impact before merging the release.".into();
            let mut short = snapshot.request.response_options[0].clone();
            short.id = hull_core::DecisionOptionId::new();
            short.label = "Short".into();
            snapshot.request.response_options.push(short);
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.select(Some(decision)));
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let height = |label| {
            items.iter().find(|item| item.label() == Some(label)).unwrap().bounds().size.height
        };
        assert_eq!(height("Wait for the final cost estimate and ask the team to review the rollout impact before merging the release."), gpui::px(64.));
        assert_eq!(height("Short"), gpui::px(48.));
        assert!(view.read(cx).choice_selection.is_none());
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn action_approval_submits_without_a_second_gate(test_cx: &mut gpui::TestAppContext) {
    use hull_core::{DecisionQuestionKind, DecisionResponseKind};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("test data directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("test host");
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let project = data.project();
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            snapshot.request.scope =
                hull_core::DecisionScope::Project(hull_core::Scope::of_project(project));
            snapshot.request.question_kind = DecisionQuestionKind::ApproveAction;
            snapshot.request.response_options[0].response = DecisionResponseKind::Approve;
            snapshot.request.response_options[0].label = "Approve".into();
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = true;
            view.select_answer_choice(decision, 0, window, cx);
            view.answer_footer(cx);

            let pending = view
                .state
                .pending_answer
                .as_ref()
                .expect("explicit action approval starts its answer");
            assert_eq!(pending.answer.payload, DecisionResponsePayload::Approve);
            assert!(view.state.answer_in_flight);
        });
    });
    window
        .condition(&view, |view, _| !view.state.answer_in_flight)
        .await;
    window.update(|_, cx| {
        let state = &view.read(cx).state;
        assert!(state.pending_answer.is_none());
        assert!(state.answer_status.as_deref().is_some_and(|status| {
            status.starts_with("Answer rejected: The question is no longer available.")
        }));
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises compact row navigation, opening, and focus restoration together."
)]
async fn compact_row_enter_opens_detail_without_answering(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::default());
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            crate::decisions_view::CloseInboxDetail,
            Some("Inbox && detail_open == true && !Input"),
        )]);
    });
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("test data directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("test host");
    let data = crate::runtime_data::test_support::create_host_project(&host);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    window.run_until_parked();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            let (snapshot, _) = crate::decisions::test_support::fixture();
            let (mut second, _) = crate::decisions::test_support::fixture();
            second.request.scope = snapshot.request.scope;
            let decision = snapshot.request.id;
            view.state.rows = vec![snapshot, second];
            view.state.status = crate::decisions::InboxStatus::Ready;
            assert!(view.state.select(Some(decision)));
            view.row_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let first = window.update(|_, cx| view.read(cx).state.selected);
    window.simulate_keystrokes("down");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert_ne!(view.state.selected, first);
        assert!(view.row_focus_handle.is_focused(window));
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.detail_open);
        assert!(!view.state.answer_in_flight);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("‹ Questions"))
        );
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let (detail_open, editor_focused, focus_handle) = {
            let view = view.read(cx);
            (
                view.detail_open,
                view.editor.read(cx).focus_handle(cx).is_focused(window),
                view.focus_handle.clone(),
            )
        };
        assert!(
            detail_open,
            "the editor keeps its plain Escape pass-through"
        );
        assert!(editor_focused);
        focus_handle.focus(window, cx);
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(!view.detail_open);
        assert!(view.row_focus_handle.is_focused(window));
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the answer-choice keyboard, draft, and submission-source behavior in one flow."
)]
fn answer_choice_requires_explicit_selection_and_preserves_custom_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use hull_core::{DecisionConstraint, DecisionResponsePayload, DecisionValue};
    use hull_runtime::DecisionInboxFilter;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let root = tempfile::tempdir().expect("test data directory");
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_owned())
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
    let (decision, option) = window.update(|window, cx| {
        let decision = view.update(cx, |view, _cx| {
            view.load_task = None;
            let (mut snapshot, _) = crate::decisions::test_support::fixture();
            let mut second = snapshot.request.response_options[0].clone();
            second.id = hull_core::DecisionOptionId::new();
            second.label = "Other".to_owned();
            snapshot.request.response_options.push(second);
            snapshot.request.scope = hull_core::DecisionScope::Project(
                hull_core::Scope::new(project, None, None).expect("project scope"),
            );
            let decision = snapshot.request.id;
            let option = snapshot.request.response_options[0].id;
            view.state.rows = vec![snapshot];
            view.state.authorized_projects = vec![project];
            view.state.status = crate::decisions::InboxStatus::Ready;
            view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
            assert!(view.state.select(Some(decision)));
            view.detail_open = false;
            let request = &view.state.selected().expect("selected question").request;
            assert!(!footer_can_answer(
                request,
                "",
                view.selected_answer_choice().is_some(),
            ));
            (decision, option)
        });
        window.draw(cx).clear(cx);
        window.blur(cx);
        window.focus_next(cx);
        decision
    });
    for _ in 0..8 {
        if window.update(|window, cx| view.read(cx).choice_focus_handle.is_focused(window)) {
            break;
        }
        window.simulate_keystrokes("tab");
    }
    assert!(window.update(|window, cx| view.read(cx).choice_focus_handle.is_focused(window)));
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    assert!(window.update(|window, cx| view.read(cx).row_focus_handle.is_focused(window)));
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        assert!(view.read(cx).detail_open);
        assert!(!view.read(cx).state.answer_in_flight);
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some("‹ Questions"))
        );
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.detail_open = false;
            view.choice_focus_handle.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });

    window.simulate_keystrokes("cmd-enter");
    let unselected = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state.answer_status.clone(),
            view.state.pending_answer.is_none(),
            view.state.answer_in_flight,
            view.choice_selection,
        )
    });
    assert_eq!(
        unselected,
        (Some("Choose an answer".to_owned()), true, false, None)
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let button = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Answer"))
            .expect("Answer button");
        assert_eq!(button.disabled(), Some(true));
    });
    window.simulate_keystrokes("down");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.selected, Some(decision));
        assert_eq!(view.choice_focus, Some((decision, 1)));
    });
    window.simulate_keystrokes("1");
    assert_eq!(
        window.update(|_, cx| view.read(cx).choice_selection),
        Some((decision, 0))
    );
    window.simulate_keystrokes("down space");
    assert_eq!(
        window.update(|_, cx| view.read(cx).choice_selection),
        Some((decision, 1))
    );
    window.simulate_keystrokes("up space");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.choice_selection, Some((decision, 0)));
        let request = &view.state.selected().expect("selected question").request;
        assert!(footer_can_answer(
            request,
            &view.state.draft,
            view.selected_answer_choice().is_some(),
        ));
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.rows[0].request.response_options.truncate(1);
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("x");
    let initial_edit = window.update(|_, cx| {
        let view = view.read(cx);
        (view.state.draft.clone(), view.state.answer_status.clone())
    });
    assert_eq!(initial_edit, ("x".into(), None));

    let draft = "Unsent custom draft".to_owned();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value(draft.clone(), window, cx);
            });
            view.state.draft.clone_from(&draft);
            view.select_answer_choice(decision, 0, window, cx);
            assert_eq!(view.state.draft, draft);
            assert_eq!(view.editor.read(cx).value(), draft);
            assert_eq!(view.choice_selection, Some((decision, 0)));
            view.state.rows[0].request.response_options[0].constraints = vec![
                DecisionConstraint::AllowedValues(vec![DecisionValue::Text("Keep".into())]),
            ];
            let request = &view.state.selected().expect("selected question").request;
            assert!(manual_answer_payload(request, "invalid retained draft").is_none());
            assert!(footer_can_answer(
                request,
                "invalid retained draft",
                view.selected_answer_choice().is_some(),
            ));
            view.state.rows[0].request.response_options[0]
                .constraints
                .clear();
        });
        window.draw(cx).clear(cx);
    });
    assert!(
        window
            .debug_bounds("Your note is kept. Answer sends the selected choice.")
            .is_some()
    );

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.read(cx).focus_handle(cx).focus(window, cx);
        });
    });
    window.simulate_keystrokes("y");
    let edited = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state.draft.clone(),
            view.selected_answer_choice(),
            view.choice_selection,
        )
    });
    assert_ne!(edited.0, draft);
    assert!(edited.0.contains('y'));
    assert!(edited.1.is_none());
    assert!(edited.2.is_none());
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("Your note is kept. Answer sends the selected choice.")
            .is_none()
    );

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let (_, custom_payload) = manual_answer_payload(
                &view.state.selected().expect("selected question").request,
                &view.state.draft,
            )
            .expect("edited draft is a valid custom answer");
            assert_eq!(
                custom_payload,
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(view.state.draft.clone()),
                }
            );

            view.select_answer_choice(decision, 0, window, cx);
            assert_eq!(view.state.draft, edited.0);
            view.answer_footer(cx);
            let pending = view
                .state
                .pending_answer
                .as_ref()
                .expect("selected preset is submitted");
            assert_eq!(pending.answer.selected_option, option);
            assert_eq!(
                pending.answer.payload,
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Keep".into()),
                }
            );
        });
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
