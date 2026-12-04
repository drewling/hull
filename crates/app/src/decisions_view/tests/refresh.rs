use super::*;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Both answer origins and switching share one mounted Inbox journey."
)]
async fn answered_inbox_distinguishes_automatic_and_manual_answers(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::test_support;
    use hull_core::{Actor, AnswerOrigin, AwayIntervalId, PresenceMode, SetPresenceInput};
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let mut automatic = test_support::ask_routed_question(&data);
    let mut manual = test_support::ask_routed_question(&data);
    manual.answer.payload = hull_core::DecisionResponsePayload::Choose {
        value: hull_core::DecisionValue::Text("Keep the original plan".into()),
    };
    let automatic_id = automatic.answer.decision;
    let manual_id = manual.answer.decision;
    executor.block_on(async {
        let policy = runtime.away_policy().await.unwrap();
        runtime
            .set_presence(SetPresenceInput {
                actor: Actor::System,
                expected_revision: policy.revision,
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })
            .await
            .unwrap();
        automatic.answer.actor = Actor::System;
        automatic.answer.origin = AnswerOrigin::Automatic {
            delegating_authority: Actor::User,
        };
        runtime.answer_decision(automatic).await.unwrap();
        runtime.answer_decision(manual).await.unwrap();
    });
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::Answered, window, cx)
    });
    window
        .condition(&view, |view, _| {
            has_row(view, automatic_id) && has_row(view, manual_id)
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| select_row(view, automatic_id, window, cx))
    });
    window
        .condition(&view, |view, _| {
            view.history_for == Some(automatic_id) && !view.history.is_empty()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .history
                .iter()
                .any(|entry| entry.contains("Answered automatically while you were away"))
        );
        view.update(cx, |view, cx| select_row(view, manual_id, window, cx));
    });
    window
        .condition(&view, |view, _| {
            view.history_for == Some(manual_id)
                && view
                    .history
                    .iter()
                    .any(|entry| entry.starts_with("Answered ·"))
        })
        .await;
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .history
                .iter()
                .any(|entry| entry.contains("Keep the original plan")),
            "the timeline retains the full manual answer, not just the option label"
        );
        assert!(
            view.read(cx)
                .history
                .iter()
                .all(|entry| !entry.contains("Answered automatically while you were away"))
        );
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Correct this answer"))
        );
    });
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
async fn compact_failed_refresh_keeps_draft_and_offers_read_retry(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::test_support;
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let decision = test_support::ask_routed_question(&data).answer.decision;
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx));
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted Inbox view");
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(700.)));
    window
        .condition(&view, |view, _| has_row(view, decision))
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.select(decision, true, window, cx));
        window.draw(cx).clear(cx);
    });
    let editor = window
        .debug_bounds("inbox-answer-editor")
        .expect("answer editor");
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("k e e p");
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).state.draft, "keep"));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("stop Runtime");
    window.update(|_, cx| view.update(cx, |view, cx| view.reload(false, cx)));
    window
        .condition(&view, |view, _| view.failed_load.is_some())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(
            has_row(view, decision),
            "refresh failure retains the question"
        );
        assert!(
            !view.state.can_answer(),
            "stale rows cannot submit an answer"
        );
    });
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(window.has_toast1::<DecisionsView>("Couldn’t refresh the Inbox.", cx));
    });
    assert!(window.debug_bounds("retry-inbox-load").is_none());
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state.error = Some("Couldn’t refresh the Inbox.".into());
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let editor = window
        .debug_bounds("inbox-answer-editor")
        .expect("retained editor");
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_keystrokes("x");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.state.draft, "keep");
        assert!(!view.state.can_answer());
    });
    let previous = window.update(|_, cx| view.read(cx).failed_load.expect("failed read").0);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.visible()
                    && item.label() == Some("Retry")
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("retry-inbox-refresh"))
            })
            .expect("compact read Retry after notice expires")
            .bounds()
            .center()
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.failed_load
                .is_some_and(|(request, _)| request != previous)
        })
        .await;
    window.update(|_, cx| {
        assert!(has_row(view.read(cx), decision));
        assert!(!view.read(cx).state.can_answer());
    });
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
async fn failed_empty_inbox_offers_one_retry(test_cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::test_support;
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, executor, data) = test_support::local_project_fixture();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("stop Runtime");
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
    window
        .condition(&view, |view, _| view.state.status == InboxStatus::Failed)
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Retry")
                    && item.bounds().top() >= gpui::px(0.)
                    && item.bounds().bottom() <= gpui::px(900.)
            })
        },
    )
    .await;
    assert_eq!(
        snapshots
            .iter()
            .filter(|item| item.role() == Some(gpui::Role::Button) && item.label() == Some("Retry"))
            .count(),
        1
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>("Couldn’t load the Inbox.", cx));
        assert_eq!(
            view.read(cx).failed_load.map(|(_, append)| append),
            Some(false)
        );
        assert_eq!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter(|item| item.visible() && item.label() == Some("Retry"))
                .count(),
            1
        );
    });
    let cursor = DecisionId::new();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state.next = Some(cursor);
            view.reload(true, cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.failed_load.is_some_and(|(_, append)| append)
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>("Couldn’t load the Inbox.", cx));
        assert_eq!(view.read(cx).state.next, Some(cursor));
        assert_eq!(
            view.read(cx).failed_load.map(|(_, append)| append),
            Some(true)
        );
        assert_eq!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter(|item| item.visible() && item.label() == Some("Retry"))
                .count(),
            1
        );
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a blocked Store read and a mounted history refresh together."
)]
async fn replacing_history_read_releases_its_foreground_slot(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::{RuntimeProjectData, test_support};
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, runtime, _setup_executor, setup_data) =
        test_support::routed_question_runtime_fixture();
    let project = setup_data.project();
    let decision = test_support::ask_routed_question(&setup_data)
        .answer
        .decision;
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime.clone(), executor.handle().clone(), project, "Inbox");
    let view_data = data.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&view_data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.state.selected == Some(decision) && !view.history.is_empty()
        })
        .await;

    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker = executor.spawn_blocking(move || {
        started_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_history(cx)));
    window.run_until_parked();
    executor.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while test_support::foreground_read_count(&data) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
    window.update(|_, cx| view.update(cx, |view, cx| view.refresh_history(cx)));
    window.run_until_parked();
    executor.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while test_support::foreground_read_count(&data) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    });
    release_tx.send(()).unwrap();
    executor.block_on(blocker).unwrap();
    window
        .condition(&view, |view, _| !view.history.is_empty())
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises an externally answered question in a mounted Inbox."
)]
async fn externally_answered_selected_question_leaves_waiting(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::test_support;
    use hull_runtime::DecisionInboxFilter;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_scratch, _runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let answer = test_support::ask_routed_question(&data);
    let decision = answer.answer.decision;
    let answering_data = data.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window
        .condition(&view, |view, _| view.state.selected == Some(decision))
        .await;
    executor
        .block_on(answering_data.answer_decision(answer))
        .expect("external answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[decision], window, cx)
        })
    });
    window
        .condition(&view, |view, _| {
            view.state.status == crate::decisions::InboxStatus::Ready
                && (view.state.selected().is_some_and(|snapshot| {
                    snapshot.request.state == hull_core::DecisionState::Answered
                }) || !view.state.rows.iter().any(|row| row.request.id == decision))
        })
        .await;
    window.update(|_, cx| {
        assert!(
            !view
                .read(cx)
                .state
                .rows
                .iter()
                .any(|row| row.request.id == decision),
            "an answered question must leave Waiting"
        )
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.state.change_filter(InboxTab::Answered);
            view.reload(false, cx);
        });
    });
    window
        .condition(&view, |view, _| {
            view.state.status == crate::decisions::InboxStatus::Ready
                && view.state.rows.iter().any(|row| row.request.id == decision)
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        let row = view
            .state
            .rows
            .iter()
            .find(|row| row.request.id == decision)
            .expect("answered row");
        assert_eq!(
            view.state.project_names.get(&project).map(String::as_str),
            Some("Test project")
        );
        assert_eq!(
            view.state
                .seat_names
                .get(&(project, row.request.origin.requester))
                .map(|(name, _)| name.as_str()),
            Some("Requester")
        );
        assert!(view.state.answer_confirmation.is_none());
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a team answer in the mounted Inbox."
)]
async fn answered_team_question_leaves_handling_group(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{Actor, ProjectId, Scope, SeatId};
    use hull_runtime::{DecisionInboxFilter, Runtime, testing::seed_inbox_questions};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().expect("scratch data");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let (mut snapshot, mut answer) = crate::decisions::test_support::fixture();
    snapshot.request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
    snapshot.request.origin.requester = seat;
    snapshot.request.route[0].holder = Actor::Seat(seat);
    answer.answer.actor = Actor::Seat(seat);
    answer.owner = Some(seat);
    let decision = answer.answer.decision;
    let project_root = root.path().canonicalize().expect("scratch root");
    seed_inbox_questions(
        &root,
        &[(project, "Inbox", &project_root)],
        &[(project, seat, "Requester")],
        [snapshot.request],
        false,
    )
    .expect("question");
    let runtime = executor
        .block_on(Runtime::open_local(root.path()))
        .expect("runtime");
    executor
        .block_on(runtime.pin_project_roots())
        .expect("pin scratch project roots");
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Inbox");
    let answering_data = data.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.state.status == InboxStatus::Ready
                && view
                    .state
                    .handling_rows
                    .iter()
                    .any(|row| row.request.id == decision)
        })
        .await;
    executor
        .block_on(answering_data.answer_decision(answer))
        .expect("team answer");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.refresh_external(&[decision], window, cx)
        })
    });
    window
        .condition(&view, |view, _| {
            view.state.status == InboxStatus::Ready
                && !view
                    .state
                    .handling_rows
                    .iter()
                    .any(|row| row.request.id == decision)
        })
        .await;
    window.update(|_, cx| {
        assert!(
            !view
                .read(cx)
                .state
                .handling_rows
                .iter()
                .any(|row| row.request.id == decision),
            "answered questions must leave the handling group"
        )
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises answer selection and subsequent project invalidation in a mounted Inbox."
)]
async fn answering_then_refreshing_an_unchanged_question_shows_no_stale_warning(
    cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    use hull_runtime::DecisionInboxFilter;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_scratch, _runtime, _executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    test_support::ask_routed_question(&data);
    test_support::ask_routed_question(&data);
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");
    window
        .condition(&view, |view, _| {
            view.state.rows.len() == 2 && view.state.selected.is_some()
        })
        .await;
    let answered = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let selected = view.state.selected.expect("selected question");
            view.select_answer_choice(selected, 0, window, cx);
            view.answer_selected_choice(cx);
            selected
        })
    });
    window
        .condition(&view, |view, _| {
            view.state.status == InboxStatus::Ready
                && view.state.selected.is_some_and(|id| id != answered)
                && !view.state.answer_in_flight
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            drop(view.refresh_external_projects(Some(&[project]), cx));
        })
    });
    window
        .condition(&view, |view, _| {
            view.state.status == InboxStatus::Ready
                && view
                    .state
                    .answer_status
                    .as_deref()
                    .is_none_or(|status| !status.contains("Checking its current status"))
        })
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).state.answer_status.is_none(),
            "unchanged question must not show a stale warning"
        )
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises retained Inbox content through a real Runtime outage and reload."
)]
async fn failed_reload_keeps_loaded_inbox_rows_and_warns(cx: &mut gpui::TestAppContext) {
    use crate::runtime_data::test_support;
    use hull_runtime::ShutdownMode;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let (_scratch, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let question = test_support::ask_routed_question(&data);
    let decision_id = question.answer.decision;
    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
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

    window
        .condition(&view, |view, _| {
            view.state.status == crate::decisions::InboxStatus::Ready
        })
        .await;
    let initial = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
        )
    });
    assert!(
        initial.0,
        "the real Runtime decision should load into Inbox"
    );
    assert_eq!(initial.1, Some(decision_id));
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("row answer draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_decision(Some(project), decision_id, window, cx);
            assert_eq!(view.editor_decision, Some(decision_id));
            assert!(view.inbox_voice_can_toggle(window));
            assert_eq!(view.editor.read(cx).value(), "row answer draft");
            assert_eq!(view.state.draft, "row answer draft");
        });
    });

    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("stop isolated Runtime after loading Inbox");
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.reload(false, cx));
        let question = &view.read(cx).state.selected().unwrap().request.question;
        let question = question.clone();
        assert_eq!(view.read(cx).state.status, InboxStatus::Loading);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some(question.as_str()))
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Loading questions"))
        );
    });
    window
        .condition(&view, |view, _| {
            view.state.status == crate::decisions::InboxStatus::Failed
        })
        .await;
    window.run_until_parked();

    let failed = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == decision_id),
            view.state.selected,
        )
    });
    assert!(failed.0, "a failed refresh must retain the last loaded row");
    assert_eq!(failed.1, Some(decision_id));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Retry")
                    && item.bounds().top() >= gpui::px(0.)
                    && item.bounds().bottom() <= gpui::px(900.)
            })
        },
    )
    .await;
    let visible_buttons = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|snapshot| snapshot.role() == Some(gpui::Role::Button))
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    assert!(
        !visible_buttons.iter().any(|label| label == "Refresh inbox"),
        "the event-driven Inbox has no manual header refresh"
    );
    assert!(
        visible_buttons.iter().any(|label| label == "Retry"),
        "a failed reload remains recoverable"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Covers scoped direct navigation, answer submission, and refreshed read-only state."
)]
async fn direct_details_are_read_only_when_answered_and_waiting_questions_remain_answerable(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    use hull_core::DecisionState;
    use hull_runtime::DecisionInboxFilter;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let (_scratch, _runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let project = data.project();
    let waiting_answer = test_support::ask_routed_question(&data);
    let waiting_id = waiting_answer.answer.decision;
    let answered_input = test_support::ask_routed_question(&data);
    let answered_id = answered_input.answer.decision;
    let expected_answer = answered_input.answer.payload.clone();
    executor
        .block_on(data.answer_decision(answered_input))
        .expect("prepare an answered direct decision");

    let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let view_for_window = view_slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let view =
            cx.new(|cx| DecisionsView::new(&data, DecisionInboxFilter::WaitingOnYou, window, cx));
        *view_for_window.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = view_slot.borrow().clone().expect("mounted Inbox view");

    macro_rules! wait_until {
        ($description:expr, $predicate:expr) => {{
            let predicate = $predicate;
            window.condition(&view, |view, _| predicate(view)).await;
        }};
    }

    wait_until!(
        "the initial filtered Inbox did not settle",
        |view: &DecisionsView| { view.state.status == crate::decisions::InboxStatus::Ready }
    );
    assert!(window.update(|_, cx| {
        let rows = &view.read(cx).state.rows;
        rows.iter().any(|row| row.request.id == waiting_id)
            && !rows.iter().any(|row| row.request.id == answered_id)
    }));

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_decision(Some(project), answered_id, window, cx);
        });
        window.draw(cx).clear(cx);
    });
    wait_until!(
        "the answered direct detail did not load",
        |view: &DecisionsView| {
            view.state.direct_detail_id() == Some(answered_id)
                && view.direct_decision_loading.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.id == answered_id)
        }
    );
    window
        .condition(&view, |view, _| {
            view.recorded_answer
                .as_ref()
                .is_some_and(|(id, _)| *id == answered_id)
        })
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.recorded_answer.as_ref().unwrap().1.payload,
            expected_answer
        );
        let selected = view.state.selected().expect("answered direct snapshot");
        assert_eq!(selected.request.scope.project(), Some(project));
        assert_eq!(selected.request.state, DecisionState::Answered);
        assert!(!view.state.can_answer());
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.change_filter(InboxTab::Answered);
            view.reload(false, cx);
        });
        window.draw(cx).clear(cx);
    });
    wait_until!(
        "the Answered Inbox did not settle before direct navigation",
        |view: &DecisionsView| {
            view.state.status == crate::decisions::InboxStatus::Ready
                && view
                    .state
                    .rows
                    .iter()
                    .any(|row| row.request.id == answered_id)
        }
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("stale answer draft", window, cx);
            });
            view.open_decision(Some(project), waiting_id, window, cx);
            assert_eq!(view.editor.read(cx).value(), "");
        });
        window.draw(cx).clear(cx);
    });
    wait_until!(
        "the waiting direct detail did not load",
        |view: &DecisionsView| {
            view.state.direct_detail_id() == Some(waiting_id)
                && view.direct_decision_loading.is_none()
                && view
                    .state
                    .selected()
                    .is_some_and(|snapshot| snapshot.request.id == waiting_id)
        }
    );
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    window.simulate_input("direct answer draft");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor_decision, Some(waiting_id));
            assert!(view.inbox_voice_can_toggle(window));
            assert_eq!(view.editor.read(cx).value(), "direct answer draft");
            assert_eq!(view.state.draft, "direct answer draft");
        });
    });
    window.update(|_, cx| {
        let view = view.read(cx);
        let selected = view.state.selected().expect("waiting direct snapshot");
        assert_eq!(selected.request.scope.project(), Some(project));
        assert_eq!(selected.request.state, DecisionState::Open);
        assert_eq!(
            view.direct_decision_target,
            Some((Some(project), waiting_id))
        );
        assert!(view.state.can_answer());
        assert!(
            !view
                .state
                .rows
                .iter()
                .any(|row| row.request.id == waiting_id)
        );
        assert!(view.state.next.is_none());
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.select_answer_choice(waiting_id, 0, window, cx);
            assert_eq!(view.state.draft, "direct answer draft");
            assert!(view.selected_answer_choice().is_some());
            view.answer_footer(cx);
        });
    });
    wait_until!(
        "the direct answer did not commit and refresh while the Answered tab was active",
        |view: &DecisionsView| {
            view.state.status == crate::decisions::InboxStatus::Ready
                && view.state.pending_answer.is_none()
                && !view.state.answer_in_flight
                && view.direct_decision_loading.is_none()
                && view.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == waiting_id
                        && snapshot.request.state == DecisionState::Answered
                })
        }
    );
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(!view.state.can_answer());
        assert!(view.state.answer_confirmation.is_some());
        assert!(view.state.draft.is_empty());
        assert!(
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == answered_id)
        );
        assert!(
            view.state
                .rows
                .iter()
                .any(|row| row.request.id == waiting_id)
        );
        assert!(view.state.next.is_none());
    });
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
    window.simulate_keystrokes("cmd-a");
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
