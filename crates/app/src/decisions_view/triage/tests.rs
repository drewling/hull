use super::*;
use gpui::Focusable as _;

fn unconfirmed_questions(
    count: usize,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    crate::runtime_data::RuntimeProjectData,
) {
    use hull_core::{DecisionHopState, DecisionRouteHop, Scope};
    use hull_runtime::{Runtime, testing::seed_inbox_questions};

    let root = tempfile::tempdir().unwrap();
    let project = hull_core::ProjectId::new();
    let requester = hull_core::SeatId::new();
    let project_root = root.path().canonicalize().unwrap();
    // Successful ask_user hooks make questions Ready and hide Ask Hull again.
    let requests = (0..count).map(|_| {
        let (snapshot, _) = crate::decisions::test_support::fixture();
        let mut request = snapshot.request;
        request.scope = hull_core::DecisionScope::Project(Scope::of_project(project));
        request.origin.requester = requester;
        request.route[0].state = DecisionHopState::Waiting;
        request.route.insert(
            0,
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: request.created_at,
                state: DecisionHopState::Current,
            },
        );
        request
    });
    seed_inbox_questions(
        &root,
        &[(project, "Inbox", &project_root)],
        &[(project, requester, "Requester")],
        requests,
        true,
    )
    .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox",
    );
    (root, executor, data)
}

async fn press_retry_during_history(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<DecisionsView>,
    decision: DecisionId,
    reads: impl Sized,
) {
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        snapshots
            .iter()
            .find(|item| {
                item.label() == Some(
                    "Ask Hull again. An earlier attempt may still be running or may already have acted.",
                )
            })
            .expect("retry button exposes the warning to assistive technology")
            .bounds()
    });
    let warning = window
        .debug_bounds("ask-hull-again-warning")
        .expect("warning visible before retry is pressed");
    assert!(warning.bottom() <= bounds.top(), "warning precedes retry");
    window.simulate_mouse_down(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    drop(reads);
    window
        .condition(view, |view, _| {
            view.history_for == Some(decision) && !view.history.is_empty()
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let current = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Ask Hull again."))
            })
            .expect("retry still available")
            .bounds();
        assert_eq!(current, bounds, "history must not move the pressed control");
    });
    window.simulate_mouse_up(
        bounds.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    window
        .condition(view, |view, _| {
            view.state.selected().is_some_and(|snapshot| {
                matches!(snapshot.away_triage, Some(AwayTriage::Claimed { .. }))
            })
        })
        .await;
}

fn assert_narrow_scroll(window: &mut gpui::VisualTestContext) {
    let editor_before = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap()
            .bounds()
    });
    let warning_before = window.debug_bounds("ask-hull-again-warning").unwrap();
    window.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(400.), gpui::px(300.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-700.))),
        ..Default::default()
    });
    let editor_after = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap()
            .bounds()
    });
    let warning_after = window.debug_bounds("ask-hull-again-warning").unwrap();
    assert!(
        editor_after.top() < editor_before.top(),
        "wheel brings answer into view"
    );
    assert!(
        editor_after.bottom() < warning_after.top(),
        "answer is not covered by the retry warning"
    );
    assert!(
        warning_after.top() < warning_before.top(),
        "retry warning scrolls with the compact detail"
    );
}

#[gpui::test]
async fn unrelated_toast_keeps_question_header_and_triage_action_clear(
    cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _executor, data) = unconfirmed_questions(1);
    let (view, window, _shell_root) =
        crate::shell::chrome_tests::mount_inbox_toast_shell(cx, data).await;
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window
        .condition(&view, |view, _| !view.state.rows.is_empty())
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.state.select(Some(view.state.rows[0].request.id));
            cx.notify();
        });
        window.push_toast(Notice::error().message("Couldn’t load Inbox details."), cx);
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let requester = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Open Requester"))
            .expect("requester metadata action is visible")
            .bounds()
    });
    let question = window.debug_bounds("inbox-detail-question").unwrap();
    let triage = window.debug_bounds("inbox-triage-obstruction").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert!(
        !shelf.intersects(&question),
        "toast {shelf:?} obscures selected question {question:?}"
    );
    assert!(
        !shelf.intersects(&requester),
        "toast {shelf:?} obscures requester metadata {requester:?}"
    );
    assert!(
        shelf.bottom() + px(12.) <= triage.top() || shelf.top() >= triage.bottom() + px(12.),
        "toast {shelf:?} covers triage {triage:?}"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a popup and notice over a real Inbox."
)]
async fn switcher_and_notice_keep_inbox_actions_clear(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastLayer, ToastWindowExt as _};
    use gpui_kit::base::Root;

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _executor, data) = unconfirmed_questions(1);
    let (view, window, _shell_root) =
        crate::shell::chrome_tests::mount_inbox_toast_shell(cx, data).await;
    window.simulate_resize(gpui::size(px(760.), px(800.)));
    window
        .condition(&view, |view, _| !view.state.rows.is_empty())
        .await;
    let trigger = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let decision = view.state.rows[0].request.id;
            view.state.select(None);
            view.select(decision, true, window, cx);
        });
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.visible()
                    && item
                        .label()
                        .is_some_and(|label| label.starts_with("Project switcher"))
            })
            .expect("project switcher is visible")
            .bounds()
            .center()
    });
    window.simulate_click(trigger, gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let popup = window
        .debug_bounds("project-switcher-menu")
        .expect("project switcher popup is open");
    let focus = window.update(|window, cx| {
        let focus = window.focused(cx);
        window.push_toast(
            Notice::error()
                .message("Couldn’t load Inbox details.")
                .with_dismiss("switcher-notice-dismiss"),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        }
        focus
    });
    window.run_until_parked();
    (0..12)
        .find_map(|_| {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                let shelf = window.toast_shelf_bounds(cx)?;
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| {
                        item.visible()
                            && item.label() == Some("Dismiss")
                            && item
                                .path()
                                .contains(&gpui::ElementId::from("switcher-notice-dismiss"))
                            && shelf.contains(&item.bounds().center())
                    })
                    .map(|_| ())
            })
        })
        .expect("notice Dismiss settles inside the flow shelf");
    let (
        requester,
        content_region,
        content,
        actionable,
        popups,
        page_nodes,
        shelf,
        dismiss,
        flow_host,
        legacy_toasts,
        toast_nodes,
    ) = window.update(|window, cx| {
        for _ in 0..4 {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }
        assert_eq!(window.focused(cx), focus, "notice preserves popup focus");
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let toast_nodes = snapshots
            .iter()
            .filter(|item| {
                item.label() == Some("Dismiss")
                    || item
                        .path()
                        .contains(&gpui::ElementId::from("switcher-notice-dismiss"))
                    || item
                        .path()
                        .contains(&gpui::ElementId::from("hull-toasts-flow-scroll"))
                    || item
                        .path()
                        .contains(&gpui::ElementId::from("hull-toasts-top"))
            })
            .map(|item| {
                (
                    item.label().map(str::to_owned),
                    item.visible(),
                    item.bounds(),
                    format!("{:?}", item.path()),
                )
            })
            .collect::<Vec<_>>();
        let legacy_toasts = snapshots
            .iter()
            .filter(|item| {
                item.visible()
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("hull-toasts-top"))
            })
            .count();
        let dismisses = snapshots
            .iter()
            .filter(|item| {
                item.visible()
                    && item.label() == Some("Dismiss")
                    && item
                        .path()
                        .contains(&gpui::ElementId::from("switcher-notice-dismiss"))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            dismisses.len(),
            1,
            "one keyed Dismiss is rendered: {toast_nodes:?}"
        );
        let shelf = window
            .toast_shelf_bounds(cx)
            .expect("AppShell flow shelf bounds");
        let dismiss = dismisses[0].bounds();
        let requester = snapshots
            .iter()
            .find(|item| item.label() == Some("Open Requester"))
            .expect("requester metadata remains visible")
            .bounds();
        let root = window.root::<Root>().flatten().expect("root");
        let root = root.read(cx);
        let content_region = root.content_bounds();
        let content = root.content_obstructions().to_vec();
        let actionable = root.actionable_bounds().to_vec();
        let popups = window.popup_obstructions().collect::<Vec<_>>();
        let page_nodes = snapshots
            .iter()
            // The empty answer field has no controls, so a notice beside the open switcher may sit over it.
            .filter(|item| item.visible() && item.role() != Some(gpui::Role::MultilineTextInput))
            .map(|item| (format!("{item:?}"), item.bounds()))
            .collect::<Vec<_>>();
        (
            requester,
            content_region,
            content,
            actionable,
            popups,
            page_nodes,
            shelf,
            dismiss,
            ToastLayer::flow_host(window, cx),
            legacy_toasts,
            toast_nodes,
        )
    });
    assert_eq!(window.debug_bounds("project-switcher-menu"), Some(popup));
    assert!(
        flow_host,
        "AppShell uses the shared flow host: {toast_nodes:?}"
    );
    assert_eq!(
        legacy_toasts, 0,
        "Root fallback lane is absent: {toast_nodes:?}"
    );
    let rendered_shelf = window
        .debug_bounds("hull-toasts-flow-scroll")
        .expect("the AppShell flow shelf is rendered");
    assert_eq!(
        rendered_shelf, shelf,
        "ScrollHandle bounds match the rendered shelf: {toast_nodes:?}"
    );
    eprintln!(
        "Inbox notice geometry: root={content_region:?} shelf={shelf:?} content={content:?} actionable={actionable:?} popups={popups:?} page_nodes={page_nodes:?}"
    );
    let question = window.debug_bounds("inbox-detail-question").unwrap();
    let triage = window.debug_bounds("inbox-triage-obstruction").unwrap();
    assert!(
        shelf.contains(&dismiss.center()),
        "Dismiss {dismiss:?} stays inside the shelf {shelf:?}"
    );
    assert!(
        !shelf.intersects(&popup),
        "notice covers popup: {shelf:?}, {popup:?}"
    );
    assert!(!content.is_empty(), "visible Inbox content is measured");
    for (bounds, _) in &content {
        assert!(
            shelf.bottom() + px(12.) <= bounds.top() || bounds.bottom() + px(12.) <= shelf.top(),
            "notice covers individual visible Inbox content {bounds:?}: {shelf:?}; all={content:?}"
        );
    }
    assert!(
        !actionable.is_empty(),
        "visible Inbox controls are registered"
    );
    assert!(
        actionable
            .iter()
            .any(|bounds| bounds.contains(&requester.center())),
        "Open Requester action is registered: requester={requester:?}, actionable={actionable:?}"
    );
    let toast_actions = page_nodes
        .iter()
        .filter(|(node, _)| node.contains("Name(\"hull-toasts-flow\")"))
        .map(|(_, bounds)| *bounds)
        .collect::<Vec<_>>();
    for bounds in &actionable {
        if toast_actions
            .iter()
            .any(|toast| toast.contains(&bounds.center()))
        {
            continue;
        }
        assert!(
            !shelf.intersects(bounds),
            "notice covers Inbox control {bounds:?}: {shelf:?}; all={actionable:?}"
        );
    }
    assert!(!popups.is_empty(), "switcher popup remains registered");
    for bounds in &popups {
        assert!(
            !shelf.intersects(bounds),
            "notice covers popup {bounds:?}: {shelf:?}"
        );
    }
    for (node, bounds) in &page_nodes {
        if !node.contains("Name(\"hull-toasts-flow\")") {
            assert!(
                !shelf.intersects(bounds),
                "notice covers visible Inbox node {node} at {bounds:?}: {shelf:?}"
            );
        }
    }
    for (name, bounds) in [
        ("question", question),
        ("requester", requester),
        ("triage", triage),
    ] {
        assert!(
            shelf.bottom() + px(12.) <= bounds.top() || shelf.top() >= bounds.bottom() + px(12.),
            "notice covers {name}: {shelf:?}, {bounds:?}"
        );
    }
}

#[gpui::test]
async fn triage_retry_returns_after_toast_without_hiding_another_question(
    cx: &mut gpui::TestAppContext,
) {
    use crate::toast_stack::ToastWindowExt as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _executor, data) = unconfirmed_questions(2);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(px(1280.), px(900.)));
    window
        .condition(&view, |view, _| view.state.rows.len() == 2)
        .await;
    let (first, second) = window.update(|window, cx| {
        let ids = view.update(cx, |view, cx| {
            let first = view.state.rows[0].request.id;
            let second = view.state.rows[1].request.id;
            view.state.select(Some(first));
            view.triage_retry_error = Some((first, view.state.rows[0].request.revision));
            cx.notify();
            (first, second)
        });
        super::super::retry_toast(window, cx, view.downgrade(), TRIAGE_ERROR, |_, _, _| {});
        window.draw(cx).clear(cx);
        ids
    });
    window.update(|window, cx| {
        assert!(window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx));
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
        view.update(cx, |view, cx| {
            view.state.select(Some(second));
            cx.notify();
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
        view.update(cx, |view, cx| {
            view.state.select(Some(first));
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    assert!(window.debug_bounds("ask-hull-again-warning").is_some());
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
    });
}

#[gpui::test]
async fn changed_revision_dismisses_stale_triage_retry(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, _executor, data) = unconfirmed_questions(1);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            DecisionsView::new(
                &data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        *capture.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(px(1280.), px(900.)));
    window
        .condition(&view, |view, _| !view.state.rows.is_empty())
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let row = &mut view.state.rows[0];
            let id = row.request.id;
            let revision = row.request.revision;
            row.request.revision = revision.next().unwrap();
            view.triage_retry_error = Some((id, revision));
            view.state.select(Some(id));
            cx.notify();
        });
        super::super::retry_toast(window, cx, view.downgrade(), TRIAGE_ERROR, |_, _, _| {});
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!window.has_toast1::<DecisionsView>(TRIAGE_ERROR, cx));
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.starts_with("Ask Hull again.")))
        );
    });
    assert!(window.debug_bounds("ask-hull-again-warning").is_some());
}

#[gpui::test]
async fn history_arriving_during_retry_click_keeps_controls_and_manual_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data) = unconfirmed_questions(2);
    let initial_data = data.clone();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &initial_data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, _| {
            view.state.rows.len() == 2 && !view.history.is_empty()
        })
        .await;
    let first = window.update(|window, cx| {
        let state = view.read(cx);
        let selected = state.state.selected.unwrap();
        let focus = state.focus_handle.clone();
        focus.focus(window, cx);
        selected
    });
    let reads = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.simulate_keystrokes("j");
    let decision = window.update(|window, cx| {
        let state = view.read(cx);
        let decision = state.state.selected.unwrap();
        assert_ne!(decision, first, "keyboard selected the other real question");
        assert_eq!(state.history_for, Some(decision));
        assert!(state.history.is_empty(), "history is held before the click");
        state.editor.read(cx).focus_handle(cx).focus(window, cx);
        decision
    });
    window.simulate_input("Keep this manual answer");
    press_retry_during_history(window, &view, decision, reads).await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "Keep this manual answer");
        assert_eq!(
            view.state.selected().unwrap().request.state,
            hull_core::DecisionState::Open
        );
    });
}

#[gpui::test]
async fn narrow_detail_scroll_reaches_manual_answer_with_retry_visible(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data) = unconfirmed_questions(1);
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        DecisionsView::new(
            &data,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            window,
            cx,
        )
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(360.)));
    window
        .condition(&view, |view, _| {
            view.state.can_answer() && !view.history.is_empty()
        })
        .await;
    window.update(|window, cx| view.read(cx).row_focus_handle.clone().focus(window, cx));
    window.simulate_keystrokes("enter");
    assert_narrow_scroll(window);
    let mut focused = false;
    for _ in 0..10 {
        focused = window.update(|window, cx| {
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        });
        if focused {
            break;
        }
        window.simulate_keystrokes("tab");
    }
    assert!(focused, "manual answer must be reachable by Tab");
    window.simulate_input("Manual answer remains available");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Manual answer remains available"
        )
    });
}
