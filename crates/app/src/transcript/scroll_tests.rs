use super::{
    LoadedTranscriptRun, OlderRunLoadState, TranscriptHistoryLoadState, TranscriptPageLoadState,
    TranscriptRow, TranscriptRowKind, TranscriptView,
};
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use hull_core::{ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, TaskId};
use hull_runtime::{SeatTranscriptRun, TranscriptContentPage, TranscriptMessageBlock};

fn seed_loaded_transcript(
    view: &mut TranscriptView,
    current_run: RunId,
    older_run: RunId,
    task: TaskId,
) {
    view.error = None;
    view.run = Some(current_run);
    view.history_lookup_allowed = true;
    view.history_load_state = TranscriptHistoryLoadState::Loaded;
    view.run_descriptors = vec![
        SeatTranscriptRun {
            run: older_run,
            state: None,
            task: Some(task),
            user_messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Older prompt".into(),
                }],
            )],
        },
        SeatTranscriptRun {
            run: current_run,
            state: None,
            task: Some(TaskId::new()),
            user_messages: vec![],
        },
    ];
    view.loaded_runs = vec![LoadedTranscriptRun {
        metadata: view.run_descriptors[1].clone(),
        descriptor_index: 1,
        next_cursor: None,
        fragment_cursor: None,
        fragment_assembly: None,
        page_load_state: TranscriptPageLoadState::Loaded,
    }];
    view.next_older_run_index = 0;
    view.rows = vec![TranscriptRow {
        run: current_run,
        kind: TranscriptRowKind::Prompt {
            task: TaskId::new(),
            index: 0,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Current prompt".into(),
                }],
            ),
        },
    }];
    view.list.reset(view.rows.len());
}

#[gpui::test]
fn older_run_scroll_defers_list_splice(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let directory = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        directory.path(),
    ));
    let runtime = executor
        .block_on(hull_runtime::open_project_free_host_runtime(
            directory.path(),
            environment,
        ))
        .unwrap()
        .runtime;
    executor
        .block_on(runtime.create_project(project, "Scroll test".into(), std::env::temp_dir()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat_id, "Builder".into(), "implementer".into()))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .next()
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Scroll test");
    // Keep the constructor from starting a history request. Enable only synthetic loaded history.
    let target = SeatViewTarget {
        project: Some(ProjectId::new()),
        seat: seat_id,
    };
    let current_run = RunId::new();
    let older_run = RunId::new();
    let task = TaskId::new();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        let mut view = TranscriptView::new(
            data.host_data(),
            target,
            seat.display_name.clone(),
            Some(&seat),
            window,
            cx,
        );
        seed_loaded_transcript(&mut view, current_run, older_run, task);
        view
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let scroll_position = window.update(|window, _| window.bounds().center());
    let scroll_event = gpui::ScrollWheelEvent {
        position: scroll_position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 1.0)),
        ..Default::default()
    };
    window.update(|window, cx| {
        window.dispatch_event(gpui::InputEvent::to_platform_input(scroll_event), cx);
    });
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.older_run_load_state,
            OlderRunLoadState::Loading(older_run)
        );
        assert!(
            view.loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == older_run),
            "scroll should insert the available older run"
        );
    });
}

fn mount_turn_page(
    test_cx: &mut gpui::TestAppContext,
    turns: impl IntoIterator<Item = (Role, String)>,
) -> (
    tempfile::TempDir,
    tokio::runtime::Runtime,
    gpui::Entity<TranscriptView>,
    &mut gpui::VisualTestContext,
) {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor
        .block_on(hull_runtime::Runtime::open_local(root.path()))
        .unwrap();
    let host = crate::runtime_data::test_support::host_without_projects(
        runtime,
        executor.handle().clone(),
    );
    let seat = host.hull_seat_id();
    let run = RunId::new();
    let blocks = turns
        .into_iter()
        .enumerate()
        .map(|(index, (role, text))| TranscriptMessageBlock {
            sequence: index as u64,
            message: Message::new(MessageId::new(), role, vec![ContentBlock::Text { text }]),
            committed_at: None,
        })
        .collect::<Vec<_>>();
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        // Keep background history from replacing the injected page.
        let unavailable = SeatViewTarget {
            project: Some(ProjectId::new()),
            seat,
        };
        let mut view = TranscriptView::new(host, unavailable, "Hull".into(), None, window, cx);
        view.target.project = None;
        view.error = None;
        view.insert_loaded_run(
            SeatTranscriptRun {
                run,
                state: None,
                task: None,
                user_messages: Vec::new(),
            },
            0,
            cx,
        );
        view.accept_content_page(
            run,
            None,
            TranscriptContentPage {
                project: None,
                run,
                high_water_sequence: None,
                blocks,
                fragment: None,
                next_cursor: None,
            },
            cx,
        )
        .unwrap();
        view
    });
    (root, executor, view, window)
}

fn short_turns() -> [(Role, String); 4] {
    [
        (Role::User, "First question".into()),
        (
            Role::Assistant,
            "A substantial first answer.\n\n".repeat(100),
        ),
        (Role::User, "Second question".into()),
        (Role::Assistant, "Second answer".into()),
    ]
}

#[gpui::test]
fn stale_turn_mark_does_not_steal_newer_focus(test_cx: &mut gpui::TestAppContext) {
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, px};
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(super::navigator_bindings());
    });
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    let (position, key) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let bounds = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Loaded turns:"))
            })
            .expect("navigator")
            .bounds();
        let key = view
            .read(cx)
            .rows
            .iter()
            .filter(|row| row.message().role() == Role::User)
            .nth(1)
            .expect("second turn")
            .key();
        (point(bounds.center().x, bounds.top() + px(7.5)), key)
    });
    window.simulate_mouse_move(position, None, Modifiers::default());
    window.update(|window, cx| {
        window.dispatch_event(
            MouseDownEvent {
                position,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        view.update(cx, |view, cx| {
            view.rows.retain(|row| row.key() != key);
            view.list.reset(view.rows.len());
            view.toolbar_focus.focus(window, cx);
            cx.notify();
        });
        assert!(
            view.read(cx).toolbar_focus.is_focused(window),
            "newer toolbar focus established"
        );
        window.dispatch_event(
            MouseUpEvent {
                position,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            view.read(cx).toolbar_focus.is_focused(window),
            "stale turn mark must not steal newer focus"
        );
    });
}

#[gpui::test]
async fn turn_navigator_keyboard_jump_pauses_tail_and_uses_loaded_turns(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
        cx.bind_keys(super::navigator_bindings());
    });
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    window.update(|window, cx| {
        assert!(view.read(cx).error.is_none());
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("of 2") && label.starts_with("Loaded turns"))
        }));
    });
    focus_turn_navigator_by_traversal(window, &view);
    window.simulate_keystrokes("home enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label().is_some_and(|label| {
                        label
                            .starts_with("Turn: First question. Reply: A substantial first answer.")
                    })
                }),
            "focused turn previews its first loaded reply"
        );
        let view = view.read(cx);
        assert!(
            !view.list.is_following_tail(),
            "explicit turn navigation must pause tail following; selected={:?}, top={}, focused={}",
            view.navigator.selection,
            view.list.logical_scroll_top().item_ix,
            view.navigator.focus.is_focused(window)
        );
        assert_eq!(view.list.logical_scroll_top().item_ix, 0);
    });
    click_second_loaded_turn(window, &view);
}

#[gpui::test]
fn retained_follow_latest_does_not_override_newer_turn_navigation(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(super::navigator_bindings());
        cx.set_reduce_motion(true);
    });
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    focus_turn_navigator_by_traversal(window, &view);
    window.simulate_keystrokes("home enter");
    let button = follow_latest_bounds(window).expect("paused transcript exposes Follow latest");
    window.update(|window, cx| {
        let before = view.read(cx).list.logical_scroll_top();
        let selected = view.read(cx).navigator.selection;
        window.dispatch_event(
            MouseDownEvent {
                position: button.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        let navigator = view.read(cx).navigator.focus.clone();
        navigator.focus(window, cx);
        navigator.dispatch_action(&super::navigator::LastTurn, window, cx);
        navigator.dispatch_action(&super::navigator::RevealTurn, window, cx);
        let after = view.read(cx).list.logical_scroll_top();
        assert_ne!(
            view.read(cx).navigator.selection,
            selected,
            "newer action selects a different turn"
        );
        assert_ne!(
            (after.item_ix, after.offset_in_item),
            (before.item_ix, before.offset_in_item),
            "newer navigation moves the transcript"
        );
        assert!(
            !view.read(cx).list.is_following_tail(),
            "newer turn navigation pauses following"
        );
        window.dispatch_event(
            MouseUpEvent {
                position: button.center(),
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        assert!(
            !view.read(cx).list.is_following_tail(),
            "retained Follow latest must not override newer navigation"
        );
    });
}

#[gpui::test]
async fn follow_latest_button_resumes_tail_after_navigator_and_wheel(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
        cx.bind_keys(super::navigator_bindings());
    });
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    assert!(
        follow_latest_bounds(window).is_none(),
        "tail following hides the control"
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.list.pause_following_tail();
            cx.notify();
        });
    });
    assert!(
        follow_latest_bounds(window).is_none(),
        "pausing at the visible end does not offer Follow latest"
    );
    focus_turn_navigator_by_traversal(window, &view);
    window.simulate_keystrokes("home enter");
    let button = follow_latest_bounds(window).expect("paused transcript exposes Follow latest");
    assert_wheel_over_follow_latest_scrolls(window, &view, button.center());
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        assert!(view.read(cx).list.is_following_tail());
        assert!(!view.read(cx).reading_focus.is_focused(window));
    });
    assert!(
        follow_latest_bounds(window).is_none(),
        "following hides the only control"
    );
    let position = window.update(|window, _| window.bounds().center());
    window.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 8.0)),
        ..Default::default()
    });
    assert!(
        follow_latest_bounds(window).is_some(),
        "ordinary wheel scrolling pauses following"
    );
    activate_follow_latest_by_keyboard(window);
    assert!(follow_latest_bounds(window).is_none());
    window.update(|window, cx| {
        assert!(view.read(cx).list.is_following_tail());
        assert!(view.read(cx).reading_focus.is_focused(window));
        window.focus_next(cx);
        assert!(window.focused(cx).is_some());
        assert!(!view.read(cx).reading_focus.is_focused(window));
        assert!(view.read(cx).list.is_following_tail());
    });
}

#[gpui::test]
async fn follow_latest_moves_toward_the_tail_before_resuming_following(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    let (start, target) = window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.list.set_follow_mode(gpui::FollowMode::Normal);
            view.list.scroll_to_reveal_item(0);
            cx.notify();
        });
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            let start = view.list.scroll_px_offset_for_scrollbar().y;
            let target = -view.list.max_offset_for_scrollbar().y;
            assert!(start > target);
            view.follow_latest(cx);
            assert!(!view.list.is_following_tail());
            assert_eq!(view.list.scroll_px_offset_for_scrollbar().y, start);
            (start, target)
        })
    });
    window.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let current = view.read(cx).list.scroll_px_offset_for_scrollbar().y;
        assert!(
            current < start && current > target,
            "first frame must move without jumping to the tail"
        );
        for _ in 0..120 {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }
        assert!(view.read(cx).list.is_following_tail());
    });
}

#[gpui::test]
async fn wheel_cancels_follow_latest_in_flight(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.list.set_follow_mode(gpui::FollowMode::Normal);
            view.list.scroll_to_reveal_item(0);
            view.follow_latest(cx);
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    let position = window.update(|_, cx| view.read(cx).list.viewport_bounds().center());
    window.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 3.0)),
        ..Default::default()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let after_wheel = view.read(cx).list.scroll_px_offset_for_scrollbar().y;
        for _ in 0..120 {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }
        assert_eq!(
            view.read(cx).list.scroll_px_offset_for_scrollbar().y,
            after_wheel
        );
        assert!(!view.read(cx).list.is_following_tail());
    });
}

#[gpui::test]
async fn reduced_motion_follow_latest_reaches_tail_without_animation(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let (_root, _executor, view, window) = mount_turn_page(test_cx, short_turns());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            assert!(view.error.is_none());
            view.list.set_follow_mode(gpui::FollowMode::Normal);
            view.list.scroll_to_reveal_item(0);
            view.follow_latest(cx);
            assert!(view.list.is_following_tail());
        });
    });
}

fn assert_wheel_over_follow_latest_scrolls(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    position: gpui::Point<gpui::Pixels>,
) {
    let before = window.update(|_, cx| view.read(cx).list.logical_scroll_top());
    window.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, -2.0)),
        ..Default::default()
    });
    window.update(|_, cx| {
        let after = view.read(cx).list.logical_scroll_top();
        assert_ne!(
            (after.item_ix, after.offset_in_item),
            (before.item_ix, before.offset_in_item),
            "wheel over the pill still scrolls the transcript"
        );
    });
}

fn follow_latest_bounds(
    window: &mut gpui::VisualTestContext,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let matching = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|item| item.label() == Some("Follow latest"))
            .collect::<Vec<_>>();
        assert!(
            matching.len() <= 1,
            "there must not be a duplicate toolbar control"
        );
        matching
            .first()
            .map(gpui_kit::base::test_support::ElementSnapshot::bounds)
    })
}

fn activate_follow_latest_by_keyboard(window: &mut gpui::VisualTestContext) {
    for _ in 0..12 {
        let focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Follow latest") && item.focused() == Some(true))
        });
        if focused {
            let key = gpui::Keystroke::parse("enter").unwrap();
            window.simulate_event(gpui::KeyDownEvent {
                keystroke: key.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(gpui::KeyUpEvent { keystroke: key });
            return;
        }
        window.update(|window, cx| window.focus_next(cx));
    }
    panic!("Follow latest must be keyboard reachable");
}

fn focus_turn_navigator_by_traversal(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
) {
    let mut reached = false;
    for _ in 0..10 {
        window.update(|window, cx| window.focus_next(cx));
        if window.update(|window, cx| view.read(cx).navigator.focus.is_focused(window)) {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "the navigator must be reachable by focus traversal"
    );
}

fn click_second_loaded_turn(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
) {
    let (bounds, previous) = window.update(|window, cx| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let bounds = snapshots
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Loaded turns:"))
            })
            .unwrap()
            .bounds();
        (bounds, view.read(cx).navigator.selection)
    });
    let second = gpui::point(bounds.center().x, bounds.top() + gpui::px(7.5));
    window.simulate_mouse_move(second, None, gpui::Modifiers::default());
    window.simulate_click(second, gpui::Modifiers::default());
    window.update(|_, cx| {
        assert_ne!(
            view.read(cx).navigator.selection,
            previous,
            "clicking a different loaded turn selects it"
        );
        assert_eq!(
            view.read(cx).navigator.hover,
            view.read(cx).navigator.selection
        );
    });
    window.simulate_keystrokes("home");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label.starts_with("Turn: First question."))),
            "keyboard selection overrides a stale mouse hover preview"
        );
    });
}

fn assert_last_loaded_turn_visible(view: &TranscriptView, window: &gpui::Window) {
    let snapshots = gpui_kit::base::test_support::snapshots(window);
    assert!(
        snapshots.iter().any(|item| item
            .label()
            .is_some_and(|label| label.contains("selected 50 of 50"))),
        "End selects the last loaded turn"
    );
    assert!(
        view.navigator.scroll.0.borrow().base_handle.offset().y < gpui::Pixels::ZERO,
        "keyboard selection reveals a turn beyond the rail viewport"
    );
}

#[gpui::test]
async fn navigator_count_excludes_unloaded_transcript_pages(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.bind_keys(super::navigator_bindings());
    });
    let (_root, _executor, view, window) = mount_turn_page(
        test_cx,
        (5..55).map(|index| {
            (
                Role::User,
                format!(
                    "Turn {index}: {}",
                    "A paragraph of real transcript text. ".repeat(15)
                ),
            )
        }),
    );
    window.simulate_resize(gpui::size(gpui::px(600.0), gpui::px(200.0)));
    window.update(|window, cx| {
        assert!(view.read(cx).error.is_none());
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|item| {
                item.label().is_some_and(|label| {
                    label.starts_with("Loaded turns:") && label.contains("of 50")
                })
            }),
            "only the 50 loaded turns belong in the navigator"
        );
        view.update(cx, |view, cx| view.navigator.focus.focus(window, cx));
    });
    window.simulate_keystrokes("home end");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_last_loaded_turn_visible(view.read(cx), window);
    });
    assert_selected_turn_survives_older_history(window, &view);
}

fn assert_selected_turn_survives_older_history(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
) {
    let (selected, previous_offset) = window.update(|window, cx| {
        let (selected, offset) = {
            let view = view.read(cx);
            let offset = view.navigator.scroll.0.borrow().base_handle.offset().y;
            view.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: gpui::Pixels::ZERO,
            });
            (view.navigator.selection, offset)
        };
        window.draw(cx).clear(cx);
        (selected, offset)
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let older = RunId::new();
            view.insert_loaded_run(
                SeatTranscriptRun {
                    run: older,
                    state: None,
                    task: None,
                    user_messages: vec![],
                },
                1,
                cx,
            );
            view.accept_content_page(
                older,
                None,
                TranscriptContentPage {
                    project: None,
                    run: older,
                    high_water_sequence: Some(4),
                    blocks: (0..5)
                        .map(|index| TranscriptMessageBlock {
                            sequence: index,
                            message: Message::new(
                                MessageId::new(),
                                Role::User,
                                vec![ContentBlock::Text {
                                    text: format!("Older turn {index}"),
                                }],
                            ),
                            committed_at: None,
                        })
                        .collect(),
                    fragment: None,
                    next_cursor: None,
                },
                cx,
            )
            .unwrap();
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert!(view.error.is_none());
        assert_eq!(
            view.navigator.selection, selected,
            "prepending history must retain the selected turn key"
        );
        assert!(
            view.navigator.scroll.0.borrow().base_handle.offset().y < previous_offset,
            "the focused selected mark remains revealed after older turns are prepended"
        );
    });
}
