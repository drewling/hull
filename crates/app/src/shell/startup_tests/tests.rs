use super::*;
use std::io::{Read, Write};

mod automatic_briefing;
mod away_return;
mod first_run_provider_attach;
mod live_messages;
mod palette_release;
mod rename_switcher;
mod seat_plan_keyboard_toggle;
mod welcome_keyboard;
mod welcome_refresh;

fn read_request(socket: &mut std::net::TcpStream) -> serde_json::Value {
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let count = socket.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "provider request ended early");
        bytes.extend_from_slice(&buffer[..count]);
        let request = String::from_utf8_lossy(&bytes);
        if let Some((head, body)) = request.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0);
            if body.len() >= length {
                return serde_json::from_str(body).unwrap();
            }
        }
    }
}

fn serve_question(listener: &std::net::TcpListener, release: &std::sync::mpsc::Receiver<()>) {
    let (mut socket, _) = listener.accept().unwrap();
    let request = read_request(&mut socket);
    let name = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .find(|name| name.contains("61736b5f75736572") || name.contains("ask_user"))
        .expect("ask_user tool is registered");
    release
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("release provider");
    let arguments =
        serde_json::json!({"question":"A new live question?","options":["Yes","No"]}).to_string();
    let delta = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_ask","type":"function","function":{"name":name,"arguments":arguments}}]},"finish_reason":null}]});
    let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    let body = format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Runs a real seat against a synchronized local provider while global Inbox is open."
)]
async fn global_inbox_receives_new_question_without_a_selected_project(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{runtime_data::test_support, seat_view::SeatViewTarget};
    use hull_core::{CommandId, RunId, SeatId};
    use hull_runtime::{DecisionInboxFilter, ShutdownMode};

    cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::local_project_fixture();
    let project = data.project();
    let other_project = hull_core::ProjectId::new();
    let other_root = root.path().join("other-project");
    std::fs::create_dir(&other_root).unwrap();
    executor
        .block_on(runtime.create_project(other_project, "Other project".into(), other_root))
        .unwrap();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Requester".into(), "worker".into()))
        .unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(executor);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let route = serde_json::json!({"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":format!("http://{}/v1", listener.local_addr().unwrap()),"api_key_env":"PATH","model":"fixture"}]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&route).unwrap(),
    )
    .unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || serve_question(&listener, &wait));
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (root_view, window) = cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<AppShell>()
            .unwrap()
    });
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let (host, inbox) = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none(), "no project selected");
        (
            shell.host_runtime_data().unwrap(),
            shell.inbox.clone().unwrap(),
        )
    });
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(0)
        })
        .await;
    let project_data = host.for_project(project, "Test project");
    let snapshot = project_data
        .load_project(crate::runtime_data::ProjectSelection::new(
            project,
            CommandId::new(),
        ))
        .await
        .result
        .unwrap();
    let seat_view = snapshot
        .seats
        .into_iter()
        .find(|item| item.seat == seat)
        .expect("requester seat");
    let started = host
        .send_seat_message(
            SeatViewTarget {
                project: Some(project),
                seat,
            },
            Some((project_data.clone(), seat_view)),
            "Ask a question".into(),
            RunId::new(),
            None,
        )
        .await
        .unwrap();
    let crate::runtime_data::SeatMessageResult::Started(started) = started else {
        panic!("seat must start");
    };
    release.send(()).unwrap();
    started
        .completion
        .await
        .expect("run completion")
        .expect("run succeeds");
    server.join().unwrap();
    let page = host
        .load_inbox(
            CommandId::new(),
            vec![project],
            DecisionInboxFilter::WaitingOnYou,
            None,
        )
        .await
        .result
        .unwrap();
    let decision = page
        .decisions
        .iter()
        .find(|item| item.request.question == "A new live question?")
        .expect("persisted question")
        .request
        .id;
    window
        .condition(&inbox, |inbox, _| {
            crate::decisions_view::tests::has_row(inbox, decision)
        })
        .await;
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(1)
        })
        .await;
    assert!(window.update(|_, cx| shell.read(cx).runtime_data.is_none()));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(other_project, "Other project".into(), false, cx);
            shell.enter_inbox(window, cx);
        });
    });
    window.update(|window, cx| {
        inbox.update(cx, |view, cx| {
            crate::decisions_view::tests::select_row(view, decision, window, cx);
        });
    });
    let targets = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Open Requester"))
        },
    )
    .await;
    let open_seat = targets
        .iter()
        .find(|item| item.label() == Some("Open Requester"))
        .unwrap();
    let open_position = open_seat.bounds().center();
    let reads = test_support::occupy_read_slots(&project_data, window).await;
    window.simulate_click(open_position, gpui::Modifiers::default());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.pending_inbox_seat, Some((project, seat)));
            shell.open_hull_conversation(window, cx);
        });
    });
    drop(reads);
    window
        .condition(&shell, |shell, _| !shell.load_in_flight)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.destination,
            crate::shell::AppDestination::HullConversation
        );
        assert!(shell.pending_inbox_seat.is_none());
    });
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.enter_inbox(window, cx));
        inbox.update(cx, |view, cx| {
            crate::decisions_view::tests::select_row(view, decision, window, cx);
        });
    });
    let targets = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Open Requester"))
        },
    )
    .await;
    let open_seat = targets
        .iter()
        .find(|item| item.label() == Some("Open Requester"))
        .unwrap();
    window.simulate_click(open_seat.bounds().center(), gpui::Modifiers::default());
    window
        .condition(&shell, |shell, cx| {
            shell.active_seat_view(cx).is_some_and(|view| {
                view.read(cx).target()
                    == SeatViewTarget {
                        project: Some(project),
                        seat,
                    }
            })
        })
        .await;
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.enter_inbox(window, cx));
        inbox.update(cx, |_, cx| {
            cx.emit(crate::decisions_view::OpenRequestingSeat {
                project: Some(project),
                seat: SeatId::new(),
            })
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.pending_inbox_seat.is_none()
                && shell.destination == crate::shell::AppDestination::ProjectHome
                && !shell.load_in_flight
        })
        .await;
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert_eq!(window.toasts(cx).len(), 1);
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The real settings, focused row, toast and max-scroll form one journey"
)]
async fn focused_provider_row_can_clear_a_persistent_toast(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{ScrollDelta, ScrollWheelEvent, div, point, prelude::*};
    use gpui_kit::base::test_support::snapshots;
    use std::time::Duration;
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let routes: Vec<_> = (1..=4)
        .map(|index| serde_json::json!({"id": format!("local-{index}"), "provider_id": format!("local-{index}"), "provider": "chat_completions", "preset": "lmstudio", "endpoint": "http://127.0.0.1:9/v1", "model": "fixture"}))
        .collect();
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&serde_json::json!({"default_route":"local-1", "routes":routes}))
            .unwrap(),
    )
    .unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(gpui::size(gpui_kit::px(760.), gpui_kit::px(480.)));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Manage OpenAI-compatible 4 models"))
        },
    )
    .await;
    let (before, viewport_before) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let bounds = snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage OpenAI-compatible 4 models"))
            .unwrap()
            .bounds();
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let viewport = root.read(cx).content_bounds();
        window.push_toast(
            Notice::error()
                .message("Catalog failed")
                .with_dismiss("provider-notice-dismiss")
                .persistent(),
            cx,
        );
        (bounds, viewport)
    });
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let first_dismiss = window.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(first_dismiss, gpui::Modifiers::default());
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let (remaining, after_dismiss, viewport_after_dismiss) = window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let viewport = root.read(cx).content_bounds();
        let bounds = snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage OpenAI-compatible 4 models"))
            .unwrap()
            .bounds();
        (window.toasts(cx).len(), bounds, viewport)
    });
    assert_eq!(remaining, 0, "final notice is dismissed");
    assert_eq!(
        before, after_dismiss,
        "provider content returns after Dismiss"
    );
    assert_eq!(
        viewport_before, viewport_after_dismiss,
        "viewport returns after Dismiss"
    );
    let mut focused_after_dismiss = false;
    for _ in 0..40 {
        window.simulate_keystrokes("tab");
        focused_after_dismiss = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window).iter().any(|item| {
                item.label() == Some("Manage OpenAI-compatible 4 models")
                    && item.focused() == Some(true)
            })
        });
        if focused_after_dismiss {
            break;
        }
    }
    assert!(
        focused_after_dismiss,
        "focus remains usable after final Dismiss"
    );
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message("Catalog failed")
                .with_dismiss("provider-notice-dismiss-again")
                .persistent(),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let mut found = false;
    for _ in 0..40 {
        window.simulate_keystrokes("tab");
        found = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window).iter().any(|item| {
                item.label() == Some("Manage OpenAI-compatible 4 models")
                    && item.focused() == Some(true)
            })
        });
        if found {
            break;
        }
    }
    assert!(found, "last route receives keyboard focus");
    let (content_region, obstructions, actionable, popups, page_nodes) =
        window.update(|window, cx| {
            let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
            let root = root.read(cx);
            let page_nodes = snapshots(window)
                .into_iter()
                .filter(|item| item.visible() && item.role().is_some())
                .map(|item| (format!("{item:?}"), item.bounds()))
                .collect::<Vec<_>>();
            (
                root.content_bounds(),
                root.content_obstructions().to_vec(),
                root.actionable_bounds().to_vec(),
                window.popup_obstructions().collect::<Vec<_>>(),
                page_nodes,
            )
        });
    assert!(
        !obstructions.is_empty(),
        "provider content remains measured"
    );
    let shelf = window.debug_bounds("hull-toasts-flow-scroll");
    eprintln!(
        "Provider notice geometry: root={content_region:?} shelf={shelf:?} content={obstructions:?} actionable={actionable:?} popups={popups:?} page_nodes={page_nodes:?}"
    );
    assert!(
        shelf.is_some(),
        "no provider shelf: root={content_region:?} content={obstructions:?} actionable={actionable:?} popups={popups:?} page_nodes={page_nodes:?}"
    );
    let shelf = shelf.expect("provider notice shelf is visible");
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
            "notice shelf overlaps provider action {bounds:?}: {shelf:?}; all={actionable:?}"
        );
    }
    for bounds in &popups {
        assert!(
            !shelf.intersects(bounds),
            "notice shelf overlaps popup {bounds:?}: {shelf:?}"
        );
    }
    let row = window.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label.starts_with("OpenAI-compatible 4;") && label.contains("Keyless route")
                })
            })
            .unwrap()
            .bounds()
    });
    let manage_button = window.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Manage OpenAI-compatible 4 models"))
            .unwrap()
            .bounds()
    });
    assert!(
        actionable
            .iter()
            .any(|bounds| bounds.contains(&manage_button.center())),
        "provider Manage button is registered: button={manage_button:?}, actionable={actionable:?}"
    );
    window.simulate_event(ScrollWheelEvent {
        position: point(gpui_kit::px(600.), gpui_kit::px(350.)),
        delta: ScrollDelta::Pixels(point(gpui_kit::px(0.), gpui_kit::px(-10000.))),
        ..Default::default()
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let max_row = window.update(|window, _| {
        snapshots(window)
            .into_iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label.starts_with("OpenAI-compatible 4;") && label.contains("Keyless route")
                })
            })
            .unwrap()
            .bounds()
    });
    assert!(
        row.top() >= shelf.bottom() + gpui_kit::px(12.),
        "focused row clears shelf"
    );
    assert!(
        max_row.top() >= shelf.bottom() + gpui_kit::px(12.),
        "last row can clear shelf at max scroll"
    );

    use gpui_component::{ElementExt as _, WindowExt as _};
    let scroll = gpui::ScrollHandle::new();
    let focus = window.update(|_, cx| cx.focus_handle().tab_stop(true));
    let seen = std::rc::Rc::<std::cell::Cell<bool>>::default();
    window.update(|window, cx| {
        window.open_owned_dialog(cx, {
            let scroll = scroll.clone();
            let focus = focus.clone();
            let seen = seen.clone();
            move |dialog, _, _| {
                dialog.child(
                    div()
                        .id("modal-scroll")
                        .debug_selector(|| "modal-scroll".into())
                        .w(gpui_kit::px(400.))
                        .h(gpui_kit::px(480.))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(
                            div().h(gpui_kit::px(800.)).child(
                                div()
                                    .id("modal-target")
                                    .debug_selector(|| "modal-target".into())
                                    .ml(gpui_kit::px(150.))
                                    .mt(gpui_kit::px(100.))
                                    .size(gpui_kit::px(24.))
                                    .track_focus(&focus)
                                    .on_prepaint(crate::components::reveal_focused(
                                        scroll.clone(),
                                        focus.clone(),
                                        seen.clone(),
                                    )),
                            ),
                        ),
                )
            }
        });
        window.draw(cx).clear(cx);
    });
    for _ in 0..8 {
        window.simulate_keystrokes("tab");
        if window.update(|window, cx| {
            window.draw(cx).clear(cx);
            focus.is_focused(window)
        }) {
            break;
        }
    }
    window.update(|window, _| assert!(focus.is_focused(window), "Tab reaches modal target"));
    let modal = window.debug_bounds("modal-scroll").unwrap();
    let target = window.debug_bounds("modal-target").unwrap();
    assert!(target.bottom() <= modal.bottom() - gpui_kit::px(4.));
    assert!(target.left() < shelf.right() && target.right() > shelf.left());
    assert!(
        !shelf.intersects(&target),
        "modal target stays outside the shelf: target={target:?}, shelf={shelf:?}, modal={modal:?}"
    );
    assert_eq!(
        scroll.offset().y,
        gpui_kit::px(0.),
        "shelf behind dialog must not scroll an already visible target"
    );
    for (bounds, _) in &obstructions {
        assert!(
            !shelf.intersects(bounds),
            "notice shelf overlaps visible provider content: {shelf:?}, {bounds:?}; all={obstructions:?}"
        );
    }
}
