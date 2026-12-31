use crate::shell::ProjectSelection;
use crate::test_wait::RealCondition as _;
use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, ShutdownMode};

struct EventConsumerHarness {
    shell: gpui::Entity<super::super::AppShell>,
    _scratch: tempfile::TempDir,
}

impl Render for EventConsumerHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.shell.clone())
    }
}

fn open_test_project(
    executor: &tokio::runtime::Runtime,
    runtime: &Runtime,
    root: &std::path::Path,
    name: &str,
) -> ProjectId {
    let project = ProjectId::new();
    let project_root = root.join(project.as_uuid().to_string());
    std::fs::create_dir_all(&project_root).expect("project root exists");
    executor
        .block_on(runtime.create_project(project, name.to_owned(), project_root))
        .expect("project is created in the Runtime");
    project
}

fn shell_harness_view(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<EventConsumerHarness>,
) -> EventConsumerHarness {
    let scratch = tempfile::tempdir().expect("scratch shell data");
    let shell_path =
        super::super::startup_tests::controlled_shell(scratch.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::super::startup_tests::scratch_launch(scratch.path(), &shell_path);
    EventConsumerHarness {
        shell: cx.new(|cx| super::super::AppShell::new(window, cx, launch)),
        _scratch: scratch,
    }
}

async fn wait_for_shell_restore(
    harness: &gpui::Entity<EventConsumerHarness>,
    window: &mut gpui::VisualTestContext,
) {
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window
        .real_condition(&shell, "scratch shell restored", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            // These tests install their own RuntimeProjectData after normal startup.
            drop(shell.run_change_task.take());
            drop(shell.runtime_host.take());
        });
    });
}

fn event_executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Runtime executor starts")
}

#[test]
fn transcript_and_plan_edits_leave_a_project_read_current_until_a_run_commit() {
    use hull_runtime::{RunChange, RuntimeChange};
    let project = ProjectId::new();
    let seat = SeatId::new();
    let (events, mut changes) = tokio::sync::broadcast::channel(128);
    let run = RunChange {
        project: Some(project),
        owner: seat,
        run: hull_core::RunId::new(),
        state: None,
    };
    for _ in 0..109 {
        events.send(RuntimeChange::Transcript(run)).unwrap();
    }
    events
        .send(RuntimeChange::Todo {
            project: Some(project),
            seat,
        })
        .unwrap();
    assert!(!super::project_changed(&mut changes, project).unwrap());
    events.send(RuntimeChange::Run(run)).unwrap();
    assert!(super::project_changed(&mut changes, project).unwrap());
    for _ in 0..129 {
        events.send(RuntimeChange::Transcript(run)).unwrap();
    }
    assert!(super::project_changed(&mut changes, project).unwrap());
}

#[gpui::test]
async fn sidebar_opens_seat_by_identity_after_roster_reorders(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    use crate::sidebar::SidebarEvent;
    use crate::view_model::{CaptureState, fixture_snapshot};

    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    let (sidebar, selected) = window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            shell.snapshot = fixture_snapshot(CaptureState::Populated);
            let selected = shell.snapshot.seats[4].seat;
            shell.snapshot.seats.reverse();
            (shell.sidebar.clone(), selected)
        })
    });
    window.update(|_, cx| {
        sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::OpenSeat(selected)));
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            let seat = shell
                .selected_index
                .and_then(|index| shell.snapshot.seats.get(index));
            assert_eq!(seat.map(|seat| seat.seat), Some(selected));
            shell.snapshot.seats.retain(|seat| seat.seat != selected);
            shell.selected_index = None;
        });
        sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::OpenSeat(selected)));
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(harness.read(cx).shell.read(cx).selected_index.is_none());
    });
}

#[gpui::test]
async fn beta_features_disclosures_are_independent_and_switches_stay_off(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{Modifiers, Role, VisualTestContext, px, size};
    use gpui_kit::base::test_support::snapshots;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    window.simulate_resize(size(px(1280.), px(900.)));
    wait_for_shell_restore(&harness, window).await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.draw(cx).clear(cx);
    });
    let controls = |window: &mut VisualTestContext, states: [bool; 2]| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = snapshots(window);
            let focused = items
                .iter()
                .filter(|item| item.try_focused() == Ok(Some(true)))
                .map(|item| item.label())
                .collect::<Vec<_>>();
            let mut expected = states.into_iter();
            ["Connected computers", "Android companion"].map(|name| {
                let find = |role| {
                    items
                        .iter()
                        .find(|item| {
                            item.role() == Some(role)
                                && item.label().is_some_and(|label| label.starts_with(name))
                        })
                        .unwrap()
                };
                let row = find(Role::Button);
                assert_eq!(
                    row.expanded(),
                    expected.next(),
                    "{name} in {states:?}, focus: {focused:?}"
                );
                let switch = find(Role::Switch);
                assert_eq!(switch.disabled(), Some(true));
                assert_eq!(switch.checked(), Some(false));
                (row.bounds().center(), switch.bounds().center())
            })
        })
    };
    let nav = window.debug_bounds("settings-nav-Beta features").unwrap();
    window.simulate_click(nav.center(), Modifiers::default());
    let [(computers, off), (_, android_off)] = controls(window, [false, false]);
    for switch in [off, android_off] {
        window.simulate_click(switch, Modifiers::default());
        controls(window, [false, false]);
    }
    window.simulate_click(computers, Modifiers::default());
    let [_, (android, _)] = controls(window, [true, false]);
    window.simulate_click(android, Modifiers::default());
    controls(window, [true, true]);
    window.simulate_click(computers, Modifiers::default());
    let [_, (android, _)] = controls(window, [false, true]);
    window.simulate_click(android, Modifiers::default());
    controls(window, [false, false]);
    let web_search = window.debug_bounds("settings-nav-Web search").unwrap();
    window.simulate_click(web_search.center(), Modifiers::default());
    window.simulate_keystrokes("down down enter");
    controls(window, [false, false]);
    // simulate_keystrokes alone omits the release that triggers GPUI's click.
    let activate = |window: &mut VisualTestContext, key: &'static str| {
        window.simulate_keystrokes("tab");
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        window.update(|window, cx| {
            window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
    };
    activate(window, "space");
    controls(window, [true, false]);
    window.simulate_keystrokes("tab right right");
    controls(window, [true, true]);
    window.simulate_keystrokes("shift-tab left left");
    controls(window, [false, true]);
    activate(window, "enter");
    controls(window, [false, false]);
}

#[gpui::test]
async fn settings_returns_to_the_same_seat_after_roster_changes(
    test_cx: &mut gpui::TestAppContext,
) {
    use super::super::AppDestination;
    use crate::view_model::{CaptureState, fixture_snapshot};

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.snapshot = fixture_snapshot(CaptureState::Populated);
            shell.selected_index = Some(1);
            shell.set_destination(AppDestination::Seats, cx);
            let selected = shell.snapshot.seats[1].seat;
            shell.open_settings(window, cx);
            shell.open_away_briefing(window, cx);
            shell.open_settings(window, cx);
            assert_eq!(shell.destination, AppDestination::Settings);
            assert_eq!(
                shell
                    .settings_return
                    .as_ref()
                    .and_then(|state| state.selected_seat),
                Some((shell.snapshot.seats[1].project, selected))
            );
            shell.snapshot.seats.remove(0);
            assert!(shell.return_from_settings(window, cx));
            assert_eq!(
                shell.snapshot.seats[shell.selected_index.unwrap()].seat,
                selected
            );
            shell.open_settings(window, cx);
            shell.snapshot.seats.retain(|row| row.seat != selected);
            assert!(shell.return_from_settings(window, cx));
            assert_eq!(shell.destination, AppDestination::ProjectHome);
            assert!(shell.selected_index.is_none());
            shell.open_away_briefing(window, cx);
            shell.open_settings(window, cx);
            assert!(shell.return_from_settings(window, cx));
            shell.dismiss_away_briefing(window, cx);
            assert_eq!(shell.destination, AppDestination::ProjectHome);
        });
    });
}

#[gpui::test]
async fn tiled_team_keeps_the_selected_recipient_offscreen_and_each_seat_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::view_model::SeatRoster;
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px};
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};

    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    // A configured, signed-in route, so the shared composer can send.
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "team-route",
            "routes": [{
                "id": "team-route", "provider_id": "team-provider", "provider": "anthropic",
                "endpoint": "https://api.anthropic.com", "api_key_env": "PATH",
                "model": "claude-haiku-5-5"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new(Vec::new())
        .with_responder(|turn, _| match turn {
            1 => text_turn("Held turn finished"),
            _ => text_turn(&"A line of project history.\n\n".repeat(60)),
        })
        .with_gate_at_call(1, std::sync::Arc::default(), release.clone());
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                RouteId::from("team-route"),
                ProviderId::from("team-provider"),
                "https://api.anthropic.com",
                "claude-haiku-5-5",
                Some(hull_runtime::CredentialRef::from("team-credential")),
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("team-provider"),
                name: "Anthropic".into(),
                adapter: std::sync::Arc::new(provider),
            }],
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("team-route")],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: RouteId::from("team-route"),
                provider_id: "team-provider".into(),
                model: "claude-haiku-5-5".into(),
                hidden_models: Vec::new(),
                provider_name: "Anthropic",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..Default::default()
        })
        .unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Team");
    let lead = SeatId::new();
    let seats: Vec<SeatId> = (0..10).map(|_| SeatId::new()).collect();
    for (index, seat) in std::iter::once(lead)
        .chain(seats.iter().copied())
        .enumerate()
    {
        executor
            .block_on(runtime.create_seat(project, seat, format!("Seat {index}"), "worker".into()))
            .expect("seat is created");
    }
    let snapshot = executor
        .block_on(runtime.seat_view_snapshot(project, 100))
        .expect("roster loads");
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Team",
        root.path().to_owned(),
    );
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| shell_harness_view(window, cx));
        *capture.borrow_mut() = Some(harness.clone());
        let shell = harness.read(cx).shell.clone();
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let harness = slot.borrow().clone().unwrap();
    wait_for_shell_restore(&harness, window).await;
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    let (first, second, last) = (seats[0], seats[1], seats[9]);
    // Debug selectors are static; a test leaks its few tile names.
    let tile = |seat: SeatId| -> &'static str { format!("team-tile-{seat}").leak() };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            let mut home = crate::project_home::ProjectHomeModel::new(
                ProjectSelection::new(project, CommandId::new()),
                "Team",
            );
            home.lead_designation =
                crate::project_home::ProjectHomeSection::Ready(hull_core::ProjectLeadDesignation {
                    state: hull_core::ProjectLeadState::Designated,
                    seat: Some(lead),
                });
            shell.project_home = Some(home);
            shell.set_roster(SeatRoster::from_runtime("Team".into(), snapshot), cx);
            shell.open_seat(first, None, window, cx);
        });
    });
    let recipient = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            let shell = shell.read(cx);
            shell
                .active_seat_view(cx)
                .map(|view| (view.read(cx).target().seat, view.clone()))
        })
    };
    let draw = |window: &mut gpui::VisualTestContext| {
        // Panel motion runs on the test clock.
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(1000));
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    };
    let label_center = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some(label) && item.visible())
                .map(|item| item.bounds().center())
        })
    };
    draw(window);
    let (_, chat) = recipient(window).expect("the first seat opens");
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Draft for the first seat");
    assert!(label_center(window, "Show team chats").is_some());
    window.simulate_keystrokes("secondary-shift-t");
    draw(window);
    draw(window);
    assert!(
        window.debug_bounds("team-tiles").is_some(),
        "the team chats tile"
    );
    assert!(label_center(window, "Show one chat").is_some());
    assert!(
        window.debug_bounds(tile(last)).is_none(),
        "a column far offscreen loads no chat"
    );

    let second_tile = window
        .debug_bounds(tile(second))
        .expect("the second seat's tile is in view");
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    let (selected, chat) = recipient(window).unwrap();
    assert_eq!(selected, second, "clicking a tile selects its seat");
    assert!(window.debug_bounds("seat-replying-to").is_some());
    // The first drag on another tile's grip resizes it and keeps the recipient.
    let first_tile = window.debug_bounds(tile(first)).unwrap();
    let grip = point(first_tile.right() - px(2.), first_tile.center().y);
    let widened = point(grip.x + first_tile.size.width, grip.y);
    window.simulate_event(gpui::MouseMoveEvent {
        position: grip,
        ..Default::default()
    });
    window.simulate_event(gpui::MouseDownEvent {
        position: grip,
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    });
    for position in [point(grip.x + px(8.), grip.y), widened] {
        window.simulate_event(gpui::MouseMoveEvent {
            position,
            pressed_button: Some(gpui::MouseButton::Left),
            ..Default::default()
        });
    }
    window.simulate_event(gpui::MouseUpEvent {
        position: widened,
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    });
    draw(window);
    assert_eq!(
        recipient(window).unwrap().0,
        second,
        "resizing another tile keeps the recipient"
    );
    assert!(
        window.debug_bounds(tile(first)).unwrap().size.width > first_tile.size.width,
        "the first drag resizes the tile"
    );
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Message for the second seat");

    let grid = window.debug_bounds("team-tiles").unwrap();
    window.simulate_event(ScrollEvent {
        position: point(grid.left() + px(40.), grid.top() + px(200.)),
        delta: ScrollDelta::Pixels(point(px(-3000.), px(0.))),
        ..Default::default()
    });
    draw(window);
    draw(window);
    assert!(
        window
            .debug_bounds(tile(second))
            .is_none_or(|tile| tile.right() <= grid.left()),
        "the selected tile scrolled offscreen"
    );
    assert!(
        window.debug_bounds(tile(last)).is_some(),
        "the last column loads once it scrolls into view"
    );
    assert_eq!(
        recipient(window).unwrap().0,
        second,
        "scrolling keeps the recipient"
    );
    window.simulate_keystrokes("enter");
    let delivered = |runtime: &Runtime| {
        executor
            .block_on(runtime.seat_transcript_runs(Some(project), second))
            .unwrap()
            .iter()
            .any(|run| run.state == Some(hull_core::RunState::Completed))
    };
    window
        .real_condition(
            &chat,
            "Send reaches the selected seat while offscreen",
            |_, _| delivered(&runtime),
        )
        .await;
    assert!(
        executor
            .block_on(runtime.seat_transcript_runs(Some(project), first))
            .unwrap()
            .is_empty(),
        "the first seat received nothing"
    );

    window.simulate_event(ScrollEvent {
        position: point(grid.left() + px(40.), grid.top() + px(200.)),
        delta: ScrollDelta::Pixels(point(px(3000.), px(0.))),
        ..Default::default()
    });
    draw(window);
    draw(window);
    let first_tile = window
        .debug_bounds(tile(first))
        .expect("scrolling back shows the first seat");
    let second_tile = window.debug_bounds(tile(second)).unwrap();
    let reading = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            shell
                .read(cx)
                .team_tiles
                .as_ref()
                .unwrap()
                .read(cx)
                .transcript(second)
                .is_some_and(|transcript| transcript.read(cx).is_reading_history())
        })
    };
    for _ in 0..8 {
        draw(window);
        window.simulate_event(ScrollEvent {
            position: second_tile.center(),
            delta: ScrollDelta::Lines(point(0., 8.)),
            ..Default::default()
        });
        if reading(window) {
            break;
        }
    }
    assert!(
        reading(window),
        "scrolling the second tile pauses following, {second_tile:?} in {grid:?}"
    );
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    let (selected, selected_chat) = recipient(window).unwrap();
    assert_eq!(selected, first);
    window
        .real_condition(
            &selected_chat,
            "the selected seat restores its draft",
            |view, cx| {
                crate::seat_view::tests::composer_value(view, cx) == "Draft for the first seat"
            },
        )
        .await;
    assert!(
        reading(window),
        "reading history survives selecting another seat"
    );
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    assert!(reading(window), "returning keeps the reader off the tail");

    // What waits for a busy seat shows in its own tile while another tile is selected.
    let (_, chat) = recipient(window).unwrap();
    let queue: &'static str = format!("team-tile-queue-{second}").leak();
    // As with `hull seat send`, each sender keeps its run's stream, so no tile can follow it.
    let mut senders = Vec::new();
    for text in ["Hold the turn", "First waiting", "Second waiting"] {
        let seat = executor
            .block_on(runtime.seat_view_snapshot(project, 100))
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == second)
            .unwrap();
        let target = crate::seat_view::SeatViewTarget {
            project: Some(project),
            seat: second,
        };
        let sender = executor
            .block_on(data.host_data().send_seat_message(
                target,
                Some((data.clone(), seat)),
                text.into(),
                hull_core::RunId::new(),
                Vec::new(),
                false,
            ))
            .unwrap();
        senders.push(sender);
    }
    let waiting = || {
        runtime
            .queued_seat_messages(Some(project), second)
            .unwrap()
            .len()
    };
    assert_eq!(waiting(), 2);
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    assert_eq!(recipient(window).unwrap().0, first);
    let entries = window.debug_bounds(queue).expect("the messages show");
    assert!(second_tile.contains(&entries.center()), "in their own tile");
    release.notify_one();
    window
        .real_condition(&chat, "the seat reads both messages", |_, _| waiting() == 0)
        .await;
    draw(window);
    assert!(
        window.debug_bounds(queue).is_none(),
        "nothing stale remains"
    );
    let transcript = window.update(|_, cx| {
        let tiles = shell.read(cx).team_tiles.as_ref().unwrap().read(cx);
        tiles.transcript(second).unwrap()
    });
    window
        .real_condition(&transcript, "the tile shows the held reply", |view, _| {
            crate::transcript::tests::settled_copy_target(view, "Held turn finished").is_some()
        })
        .await;
    window.simulate_click(second_tile.center(), Modifiers::default());
    draw(window);
    window.simulate_click(first_tile.center(), Modifiers::default());
    draw(window);
    assert!(window.debug_bounds(queue).is_none());
    // The newly opened seat's header settles a frame later.
    draw(window);
    let toggle = label_center(window, "Show one chat").unwrap();
    window.simulate_click(toggle, Modifiers::default());
    // The grid leaves over the panel motion, then the single chat takes its place.
    for _ in 0..8 {
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(100));
        draw(window);
    }
    assert!(window.debug_bounds("team-tiles").is_none());
    assert_eq!(
        recipient(window).unwrap().0,
        first,
        "one chat opens the selected seat"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .expect("Runtime drains after the tiled team test");
}

#[gpui::test]
async fn reloading_a_project_keeps_it_on_screen_and_queues_one_refresh(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::project_home::ProjectHomeSection;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = open_test_project(&executor, &runtime, root.path(), "Busy");
    executor
        .block_on(runtime.create_seat(project, SeatId::new(), "Worker".into(), "worker".into()))
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Busy",
    );
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data.clone());
            shell.request_project_entry_load(cx);
        });
    });
    let loaded = |shell: &mut super::super::AppShell,
                  _: &mut gpui::Context<super::super::AppShell>| {
        shell.project_home_task.is_none() && !shell.project_home_refresh_queued
    };
    window.real_condition(&shell, "home loaded", loaded).await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.request_project_entry_load(cx);
            let home = shell.project_home.as_ref().unwrap();
            assert!(matches!(home.seats, ProjectHomeSection::Ready(_)));
            assert!(matches!(home.metadata, ProjectHomeSection::Ready(_)));
            // Changes while that load runs wait for it instead of restarting it.
            let window = shell.window_handle;
            shell.refresh_change_home(data.clone(), window, cx);
            shell.refresh_change_home(data.clone(), window, cx);
            assert!(shell.project_home_refresh_queued);
        });
    });
    window
        .real_condition(&shell, "queued refresh", loaded)
        .await;
}

#[gpui::test]
async fn a_delivered_result_opens_clears_and_comes_back(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::completed_results::{
        ClearResults, CompletedResults, CompletedResultsPage, OutcomeContentState,
    };
    use hull_core::{CreateWorkInput, Message, Role, RunId, Scope, TaskId};
    use hull_runtime::{ProviderId, ProviderRegistration, Route, RouteId};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = event_executor();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let route = RouteId::from("primary");
    let mission = hull_core::MissionId::new();
    let scope = Scope::new(project, Some(mission));
    let runtime = executor.block_on(async {
        // Only agents create missions, so the Store seeds one before Runtime owns it.
        let store = hull_store::Store::open(root.path().join("hull.sqlite")).unwrap();
        let project_root = std::fs::canonicalize(root.path()).unwrap();
        store
            .create_project(project, "Hull", &project_root)
            .unwrap();
        store
            .create_mission(hull_core::CreateMissionInput {
                project,
                mission,
                name: "Release checklist".into(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
        drop(store);
        let runtime = Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                route.clone(),
                ProviderId::from("primary"),
                "https://example.invalid",
                "scripted",
                None,
            )],
            vec![ProviderRegistration {
                id: ProviderId::from("primary"),
                name: "scripted".into(),
                adapter: std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![
                    hull_runtime::testing::text_turn(&format!(
                        "Install instructions checked. They work on a clean Mac.{}",
                        "\n\nAnother step was checked.".repeat(80)
                    )),
                ])),
            }],
        )
        .await
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
                ..Default::default()
            })
            .unwrap();
        runtime
            .create_seat(project, seat, "Builder".into(), "builder".into())
            .await
            .unwrap();
        runtime
            .create_user_requested_work(CreateWorkInput {
                task,
                scope,
                title: "Check the instructions".into(),
                outcome: "Check the instructions".into(),
                done_condition: Some("Checked".into()),
                owner: seat,
                input: vec![Message::from_text(Role::User, "Check the instructions")],
            })
            .await
            .unwrap();
        runtime
            .send_to_seat(hull_runtime::DeliverSeatMessageInput {
                steer_busy: false,
                seat,
                message: Message::from_text(Role::User, "Check the instructions"),
                execution: hull_runtime::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((scope, task)),
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
        runtime
    });
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Hull",
    );
    let (harness, window) = test_cx.add_window_view(shell_harness_view);
    wait_for_shell_restore(&harness, window).await;
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.snapshot.project_name = Some("Hull".into());
            shell.show_project_home(cx);
            shell.request_project_entry_load(cx);
            shell.sync_destination_views(window, cx);
        });
    });
    let results = window.update(|_, cx| shell.read(cx).completed_results.clone().unwrap());
    let listed = |count: usize| {
        move |results: &mut CompletedResults, _: &mut gpui::Context<CompletedResults>| {
            !results.busy()
                && matches!(&results.items, CompletedResultsPage::Ready(page) if page.items.len() == count)
        }
    };
    window
        .real_condition(&results, "delivered result listed", listed(1))
        .await;
    window.update(|window, cx| {
        results.update(cx, |results, cx| results.open_result(task, window, cx));
    });
    window
        .real_condition(&results, "report read", |results, _| {
            results
                .open
                .as_ref()
                .is_some_and(|open| open.report.content == OutcomeContentState::Loaded)
        })
        .await;
    window.run_until_parked();
    assert!(window.debug_bounds("completed-result-report").is_some());
    // A long report has nothing below to Tab to, so Page Down scrolls it.
    window.simulate_keystrokes("pagedown");
    window.update(|_, cx| assert!(results.read(cx).scroll.offset().y < gpui::px(0.)));

    let cleared = window.update(|_, cx| {
        let item = &results.read(cx).open.as_ref().unwrap().item;
        std::collections::HashSet::from([hull_core::WorkDismissalIdentity {
            work_id: item.task.to_string(),
            revision: item.task_revision,
        }])
    });
    let clear = |window: &mut gpui::VisualTestContext, action: ClearResults| {
        window.update(|_, cx| results.update(cx, |results, cx| results.clear(action, cx)));
    };
    clear(window, ClearResults::Items(cleared.clone()));
    window
        .real_condition(&results, "cleared from its page", listed(0))
        .await;
    window.update(|_, cx| assert!(results.read(cx).open.is_none()));
    clear(window, ClearResults::Undo);
    window.real_condition(&results, "undone", listed(1)).await;
    clear(window, ClearResults::Items(cleared));
    window
        .real_condition(&results, "cleared again", listed(0))
        .await;
    // Its mission still lists the finished task, which opens the cleared result.
    window.update(|_, cx| {
        let view = shell.read(cx).project_home_view.clone();
        view.update(cx, |view, cx| {
            assert!(view.open(crate::shell::ProjectHomeRow::Mission(mission), cx));
        });
    });
    window.run_until_parked();
    // Tab goes from the mission row past its menu to the task.
    window.update(|window, cx| {
        let row = crate::shell::ProjectHomeRow::Mission(mission);
        let focus = shell.read(cx).project_home_view.read(cx).row_focus()[&row].clone();
        focus.focus(window, cx);
        window.focus_next(cx);
        window.focus_next(cx);
    });
    window.run_until_parked();
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(results.read(cx).open.as_ref().unwrap().item.task, task);
        results.update(cx, |results, cx| results.back(window, cx));
    });
    clear(window, ClearResults::Restore);
    window
        .real_condition(&results, "cleared results shown", listed(1))
        .await;
}
