use super::*;
use crate::palette::{PaletteCommandId, PaletteResultId};
use crate::test_wait::RealCondition as _;
use gpui::{Modifiers, MouseButton, point};

pub(super) async fn mount_roster_shell(
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::Entity<AppShell>,
    &mut gpui::VisualTestContext,
    tempfile::TempDir,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("scratch shell data");
    let (shell, window) = mount_roster_shell_at(cx, root.path()).await;
    (shell, window, root)
}

pub(super) async fn mount_roster_shell_at<'a>(
    cx: &'a mut gpui::TestAppContext,
    root: &std::path::Path,
) -> (gpui::Entity<AppShell>, &'a mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    let launch = roster_launch(root);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    restore_and_set_roster(&shell, window).await;
    (shell, window)
}

fn roster_launch(root: &std::path::Path) -> crate::launch::AppLaunch {
    let shell = super::startup_tests::controlled_shell(root, "exec /bin/sh -c \"$3\"");
    super::startup_tests::scratch_launch(root, &shell)
}

async fn restore_and_set_roster(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) {
    window
        .real_condition(shell, "scratch shell restored", |shell, _| {
            shell.runtime_host.is_some() && shell.destination_restore_finished
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.snapshot =
                crate::view_model::fixture_snapshot(crate::view_model::CaptureState::Populated);
            shell.set_destination(AppDestination::Seats, cx);
            cx.notify();
        })
    });
}

fn mount_seat_project(
    shell: &mut AppShell,
    data: crate::runtime_data::RuntimeProjectData,
    view: hull_core::SeatView,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) {
    let project = view.project;
    let project_item = hull_core::ProjectListItem {
        running: false,
        id: project,
        name: "Project".into(),
        root: std::env::temp_dir(),
        created_at: hull_core::Timestamp::now(),
        order: 0,
        archived_at: None,
        added_folders: Vec::new(),
    };
    let sidebar = cx.new(|_| Sidebar::new(vec![project_item]));
    cx.subscribe_in(&sidebar, window, AppShell::on_sidebar_event)
        .detach();
    shell.sidebar = sidebar;
    shell.snapshot.project_name = Some("Project".into());
    shell.snapshot.availability = crate::view_model::RosterAvailability::Available;
    shell.snapshot.seats = vec![view.clone()];
    shell.runtime_data = Some(data);
    let mut home = crate::project_home::ProjectHomeModel::new(
        crate::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new()),
        "Project",
    );
    home.seats = crate::project_home::ProjectHomeSection::Ready(vec![
        crate::project_home::ProjectHomeSeat {
            view,
            role: Some("lead".into()),
        },
    ]);
    shell.project_home = Some(home);
    shell.sync_sidebar(cx);
    cx.notify();
}

#[gpui::test]
fn project_home_ignores_a_late_inbox_click_after_switching_projects(cx: &mut gpui::TestAppContext) {
    use crate::project_home::{PROJECT_HOME_QUESTION_LIMIT, ProjectHomeModel, ProjectHomeSection};
    let home = || {
        let selection = crate::runtime_data::ProjectSelection::new(
            hull_core::ProjectId::new(),
            hull_core::CommandId::new(),
        );
        let mut home = ProjectHomeModel::new(selection, "Project");
        home.needs_you = ProjectHomeSection::Ready(
            (0..=PROJECT_HOME_QUESTION_LIMIT)
                .map(|_| crate::decisions::test_support::fixture().0)
                .collect(),
        );
        home
    };
    let (first, second) = (home(), home());
    let view = cx.new(project_home_view::ProjectHomeView::new);
    view.update(cx, |view, cx| {
        view.sync(Some(&first), cx);
        let old = ProjectHomeRow::Inbox(first.project);
        assert!(view.open(old, cx));
        view.sync(Some(&second), cx);
        assert!(!view.row_focus().contains_key(&old));
        assert!(!view.open(old, cx));
        assert!(view.open(ProjectHomeRow::Inbox(second.project), cx));
    });
}

/// A seat's Terminal keeps running while another seat is shown: a command started before the
/// switch finishes in the same session, which the seat shows again on return at the height it was
/// left and with keys going to the shell. Deleting the seat ends its session.
#[gpui::test]
async fn switching_seats_keeps_each_seats_terminal_running(test_cx: &mut gpui::TestAppContext) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (shell, window, root) = mount_roster_shell(test_cx).await;
    // The seats live in the shell's own Runtime, which opens their Terminal folders.
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second] = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [(first_seat, "Builder"), (second, "Reviewer")] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let first_target = SeatViewTarget {
        project: Some(first.project),
        seat: first.seat,
    };
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
                assert_eq!(
                    shell
                        .active_seat_view(cx)
                        .map(|view| view.read(cx).target().seat),
                    Some(seat)
                );
            });
        });
    };
    let (done, kept) = (root.path().join("done.txt"), root.path().join("k"));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first.seat, window);
    window.update(|window, cx| {
        let view = shell.read(cx).seat_view.clone().unwrap();
        view.update(cx, |view, cx| view.open_terminal(window, cx));
    });
    window
        .real_condition_for(&shell, SHELL_WAIT, "Terminal opens", |shell, _| {
            shell.seat_terminals.contains_key(&first_target)
        })
        .await;
    let session = window.update(|_, cx| shell.read(cx).seat_terminals[&first_target].0.clone());
    let wait_command = if cfg!(windows) {
        format!(
            "powershell.exe -NoProfile -Command \"Start-Sleep -Seconds 1; Set-Content -LiteralPath '{}' -Value done\"",
            done.display()
        )
    } else {
        format!("sleep 1; echo done > '{}'", done.display())
    };
    window.write_to_clipboard(gpui::ClipboardItem::new_string(wait_command));
    window.simulate_keystrokes(if cfg!(windows) {
        "ctrl-shift-v enter"
    } else {
        "secondary-v enter"
    });
    // Drag the panel's top edge up to make it taller.
    window.update(|window, cx| window.draw(cx).clear(cx));
    let panel = window.debug_bounds("terminal-panel").unwrap();
    let edge = point(panel.center().x, panel.origin.y);
    window.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    for step in 1..=4 {
        let to = point(edge.x, edge.y - px(20. * step as f32));
        window.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    }
    window.simulate_mouse_up(
        point(edge.x, edge.y - px(80.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    window.update(|window, cx| window.draw(cx).clear(cx));
    let height = window.debug_bounds("terminal-panel").unwrap().size.height;
    assert!(height > panel.size.height, "the drag made the panel taller");

    select(second, window);
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window.debug_bounds("terminal-panel").is_none(),
        "the other seat shows no Terminal"
    );
    window
        .real_condition_for(&shell, SHELL_WAIT, "the hidden command finishes", |_, _| {
            done.exists()
        })
        .await;

    select(first.seat, window);
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        window
            .debug_bounds("terminal-panel")
            .map(|panel| panel.size.height),
        Some(height),
        "returning shows the seat's Terminal at the height it was left"
    );
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.seat_terminals[&first_target].0, session,
            "the same session"
        );
    });
    // The terminal had focus when the seat was left, so typing goes to the shell again.
    window.write_to_clipboard(gpui::ClipboardItem::new_string(format!(
        "cd \"{}\"",
        root.path().display()
    )));
    window.simulate_keystrokes(if cfg!(windows) {
        "ctrl-shift-v enter m k d i r space k enter"
    } else {
        "secondary-v enter t o u c h space k enter"
    });
    window
        .real_condition_for(&shell, SHELL_WAIT, "typed keys reach the shell", |_, _| {
            kept.exists()
        })
        .await;

    // An agent removes the first seat while the other one is shown.
    select(second, window);
    let ended = session.downgrade();
    drop(session);
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let mut snapshot = executor
                .block_on(host.runtime.seat_view_snapshot(project, 20))
                .unwrap();
            snapshot.seats.retain(|seat| seat.seat != first_seat);
            shell.apply_project_event_seat_snapshot(&snapshot, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(!shell.read(cx).seat_terminals.contains_key(&first_target));
        assert!(
            ended.upgrade().is_none(),
            "the deleted seat's shell is ended"
        );
    });
}

/// A message waiting for a busy seat is still offered for Take back after the user switches to
/// another seat and returns, and taking it back puts it ahead of a newer draft.
#[gpui::test]
async fn switching_seats_keeps_a_queued_message_that_can_be_taken_back(
    test_cx: &mut gpui::TestAppContext,
) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 1, Some("wrong database"));
    let (shell, window) = mount_roster_shell_at(test_cx, root.path()).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second] = [hull_core::SeatId::new(), hull_core::SeatId::new()];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [(first_seat, "Builder"), (second, "Reviewer")] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let waiting = || {
        host.runtime
            .queued_seat_messages(Some(project), first_seat)
            .unwrap()
            .len()
    };
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
                assert_eq!(
                    shell
                        .active_seat_view(cx)
                        .map(|view| view.read(cx).target().seat),
                    Some(seat)
                );
            });
        });
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first_seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat history loads", |shell, cx| {
            shell.seat_view.as_ref().is_some_and(|view| {
                crate::seat_view::tests::transcript(view.read(cx))
                    .read(cx)
                    .is_history_settled()
            })
        })
        .await;
    let send = |text: &str, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            let view = shell.read(cx).seat_view.clone().unwrap();
            view.update(cx, |view, cx| view.focus_composer(window, cx));
        });
        window.simulate_input(text);
        window.simulate_keystrokes("enter");
    };
    send("first message", window);
    // The seat is busy once its first run starts, so the next message waits.
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat is busy", |_, _| {
            executor
                .block_on(host.runtime.active_seat_run(Some(project), first_seat))
                .unwrap()
                .is_some()
        })
        .await;
    // Runtime can report a run or queue entry before the view clears the submitted draft.
    let wait_for_composer = |window: &mut gpui::VisualTestContext, expected: &str| {
        let deadline = std::time::Instant::now() + SHELL_WAIT;
        while !window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Message Builder") && item.value() == Some(expected)
                })
        }) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for Builder's composer to contain {expected:?}"
            );
            window.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait_for_composer(window, "");
    // The provider holds the first request, so the seat cannot read a queued message before this.
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");
    // Cancel both ways of quitting while the real provider request is still outstanding.
    window.update(|window, cx| {
        cx.set_global(crate::QuitWarningState::default());
        cx.on_action(crate::quit);
        crate::install_quit_guard(window, cx);
    });
    let cancel_quit = |window: &mut gpui::VisualTestContext| {
        window.run_until_parked();
        let (warning, detail) = window
            .pending_prompt()
            .expect("active work must be protected");
        assert_eq!(warning, "Quitting will interrupt active work.");
        if cfg!(windows) {
            assert!(detail.contains("Esc"));
        }
        window.simulate_prompt_answer("Cancel");
        window.run_until_parked();
        assert!(host.runtime.has_outstanding_work());
    };
    assert!(!window.simulate_close());
    cancel_quit(window);
    window.update(|window, cx| window.dispatch_action(Box::new(crate::Quit), cx));
    cancel_quit(window);
    send("use the wrong database", window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the message waits", |_, _| {
            waiting() == 1
        })
        .await;

    wait_for_composer(window, "");
    select(second, window);
    select(first_seat, window);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let take_back = window
        .debug_bounds("seat-chat.take-back-0")
        .expect("returning shows Take back for the waiting message")
        .center();

    window.simulate_input("also run the tests");
    window.simulate_click(take_back, Modifiers::default());
    window
        .real_condition_for(&shell, SHELL_WAIT, "the message is taken back", |_, _| {
            waiting() == 0
        })
        .await;
    // Runtime hands the message back before the view puts it in the composer.
    wait_for_composer(window, "use the wrong database\n\nalso run the tests");
    reply();
    server.join().unwrap();
}

/// Text typed into a seat's composer and not sent is still there after switching to another seat
/// and straight back.
#[gpui::test]
async fn switching_seats_keeps_an_unsent_draft(test_cx: &mut gpui::TestAppContext) {
    const SHELL_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (shell, window) = mount_roster_shell_at(test_cx, root.path()).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    let [first_seat, second, third] = [
        hull_core::SeatId::new(),
        hull_core::SeatId::new(),
        hull_core::SeatId::new(),
    ];
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    for (seat, name) in [
        (first_seat, "Builder"),
        (second, "Reviewer"),
        (third, "Tester"),
    ] {
        executor
            .block_on(
                host.runtime
                    .create_seat(project, seat, name.into(), "worker".into()),
            )
            .unwrap();
    }
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats
        .iter()
        .find(|seat| seat.seat == first_seat)
        .unwrap()
        .clone();
    let data = host.for_project(project, "Project");
    let select = |seat: hull_core::SeatId, window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.selected_index = shell.snapshot.seats.iter().position(|s| s.seat == seat);
                shell.sync_seat_view(window, cx);
                assert_eq!(
                    shell
                        .active_seat_view(cx)
                        .map(|view| view.read(cx).target().seat),
                    Some(seat)
                );
            });
        });
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(shell, data.clone(), first.clone(), window, cx);
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::Seats, cx);
        });
    });
    select(first_seat, window);
    window
        .real_condition_for(&shell, SHELL_WAIT, "the seat history loads", |shell, cx| {
            shell.seat_view.as_ref().is_some_and(|view| {
                crate::seat_view::tests::transcript(view.read(cx))
                    .read(cx)
                    .is_history_settled()
            })
        })
        .await;
    window.update(|window, cx| {
        let view = shell.read(cx).seat_view.clone().unwrap();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("queued alpha");
    // A historical notice has no project or task. Only the latest click should navigate.
    let original = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let original = shell.active_seat_view(cx).unwrap().clone();
            for recipient in [third, second] {
                shell.open_seat_link(
                    None,
                    recipient,
                    seat_selection::SeatLink::Handoff(None),
                    window,
                    cx,
                );
            }
            original
        })
    });
    window
        .real_condition(&shell, "second recipient opens", |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target().seat == second)
        })
        .await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.return_from_handoff(window, cx);
        })
    });
    window
        .real_condition(
            &shell,
            "Back restores the original conversation",
            |shell, cx| shell.active_seat_view(cx) == Some(&original),
        )
        .await;
    for _ in 0..3 {
        select(second, window);
        select(third, window);
        select(first_seat, window);
    }
    window
        .real_condition_for(
            &shell,
            SHELL_WAIT,
            "the composer keeps the unsent draft",
            |shell, cx| {
                shell.active_seat_view(cx).is_some_and(|view| {
                    crate::seat_view::tests::composer_value(view.read(cx), cx) == "queued alpha"
                })
            },
        )
        .await;
}

#[gpui::test]
async fn lead_navigation_uses_current_designation_without_project_home(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (shell, window, root) = mount_roster_shell(test_cx).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    let lead = executor
        .block_on(host.runtime.ensure_default_project_lead(project))
        .unwrap()
        .designation
        .seat
        .unwrap();
    let next = hull_core::SeatId::new();
    executor
        .block_on(
            host.runtime
                .create_seat(project, next, "Next".into(), "worker".into()),
        )
        .unwrap();
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats.iter().find(|seat| seat.seat == lead).unwrap().clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(
                shell,
                host.for_project(project, "Project"),
                first,
                window,
                cx,
            );
            shell.snapshot.seats = seats;
            // The rest of Project Home stays loading throughout this lookup.
            shell.open_lead_chat(window, cx);
        })
    });
    window
        .real_condition(&shell, "lead opens", |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target().seat == lead)
        })
        .await;
    executor
        .block_on(host.runtime.transfer_project_lead(project, lead, next))
        .unwrap();
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_lead_chat(window, cx)));
    window
        .real_condition(&shell, "new lead opens", |shell, cx| {
            shell
                .active_seat_view(cx)
                .is_some_and(|view| view.read(cx).target().seat == next)
        })
        .await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_lead_chat(window, cx);
            shell.set_destination(AppDestination::Settings, cx);
        })
    });
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(shell.read(cx).destination, AppDestination::Settings));

    // Project files open from a screen with no chat: the lead's chat, with this project's tree.
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.execute_palette_result(
                PaletteResultId::Command(PaletteCommandId::BrowseProjectFiles),
                "",
                false,
                window,
                cx,
            );
        })
    });
    window
        .real_condition(&shell, "project files open", |shell, cx| {
            shell.active_seat_view(cx).is_some_and(|view| {
                let view = view.read(cx);
                view.target().project == Some(project)
                    && view.target().seat == next
                    && view.file_preview.read(cx).is_open()
            })
        })
        .await;
}

/// Keys go to the focused element, so every screen depends on the shell taking focus back when
/// that element is no longer drawn.
#[gpui::test]
async fn shortcuts_still_work_after_the_focused_element_leaves_the_screen(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(crate::theme::init_test_app);
    let (shell, window, _root) = mount_roster_shell(test_cx).await;
    let draw = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.run_until_parked();
    };
    draw(window);
    // The switcher lives inside the full-height sidebar.
    let sidebar = window.debug_bounds("titlebar-sidebar").unwrap();
    let toggle = window.debug_bounds("sidebar-toggle").unwrap();
    let inset = toggle.left() - sidebar.left();
    let expected = if cfg!(windows) { 12. } else { 76. };
    // The toggle sits inside a one-pixel focus ring.
    assert!(
        inset >= px(expected) && inset <= px(expected + 1.),
        "{toggle:?}"
    );
    let switcher = window.debug_bounds("project-switcher").unwrap();
    assert!(
        switcher.right() <= sidebar.right(),
        "{switcher:?} {sidebar:?}"
    );
    // Held, as a view holds the handle of an element it has stopped drawing.
    let hidden = window.update(|window, cx| {
        let hidden = cx.focus_handle();
        hidden.focus(window, cx);
        hidden
    });
    draw(window);
    window.simulate_keystrokes("secondary-i");
    window.update(|_, cx| assert_eq!(shell.read(cx).destination, AppDestination::Inbox));
    window.simulate_keystrokes("secondary-k");
    window.update(|_, cx| assert!(shell.read(cx).palette_is_open(cx)));
    drop(hidden);
}

/// A seat that needs the user leads the project header, and its button opens that seat.
#[gpui::test]
async fn project_header_opens_the_seat_that_needs_attention(test_cx: &mut gpui::TestAppContext) {
    use crate::project_home::ProjectHomeSection;
    test_cx.update(crate::theme::init_test_app);
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (shell, window, root) = mount_roster_shell(test_cx).await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = hull_core::ProjectId::new();
    executor
        .block_on(
            host.runtime
                .create_project(project, "Project".into(), root.path().to_owned()),
        )
        .unwrap();
    let lead = executor
        .block_on(host.runtime.ensure_default_project_lead(project))
        .unwrap()
        .designation
        .seat
        .unwrap();
    let broken = hull_core::SeatId::new();
    executor
        .block_on(
            host.runtime
                .create_seat(project, broken, "Broken".into(), "worker".into()),
        )
        .unwrap();
    let seats = executor
        .block_on(host.runtime.seat_view_snapshot(project, 20))
        .unwrap()
        .seats;
    let first = seats.iter().find(|seat| seat.seat == lead).unwrap().clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            mount_seat_project(
                shell,
                host.for_project(project, "Project"),
                first,
                window,
                cx,
            );
            shell.snapshot.seats = seats;
            shell.set_destination(AppDestination::ProjectHome, cx);
            shell.request_project_home_load(cx);
        })
    });
    window
        .real_condition(&shell, "project home loads", |shell, _| {
            // A read still in flight would replace the seat states set below.
            shell.project_home_task.is_none()
                && shell.project_home.as_ref().is_some_and(|home| {
                    matches!(&home.seats, ProjectHomeSection::Ready(seats) if seats.len() == 2)
                        && matches!(home.active_work, ProjectHomeSection::Ready(_))
                })
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            let home = shell.project_home.as_mut().unwrap();
            let ProjectHomeSection::Ready(seats) = &mut home.seats else {
                unreachable!("loaded above");
            };
            let seat = seats.iter_mut().find(|seat| seat.view.seat == broken);
            seat.unwrap().view.attention = hull_core::SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::Failed,
            };
            cx.notify();
        })
    });
    window.run_until_parked();
    let button = window
        .debug_bounds("project-home-attention-failed")
        .expect("the failed seat leads the header");
    assert!(
        window
            .debug_bounds("project-home-attention-interrupted")
            .is_none()
    );
    assert!(
        button.size.width > button.size.height,
        "the label is not clipped to an icon button"
    );
    window.simulate_click(button.center(), Modifiers::default());
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::Seats);
        let index = shell.selected_index.unwrap();
        assert_eq!(shell.snapshot.seats[index].seat, broken);
    });
}
