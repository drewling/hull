use super::*;
use futures_util::FutureExt as _;
use gpui::Modifiers;
use serde_json::Value;
use std::{
    io::Write,
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const FIRST_PROMPT: &str = "First local request";
const FIRST_REPLY: &str = "First local response";
const SECOND_PROMPT: &str = "Continue the same conversation";
const SECOND_REPLY: &str = "Second local response";

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Mounts one complete seat-to-Settings round trip."
)]
async fn seat_connect_opens_providers_and_returns_to_the_unsent_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let (root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Builder".into(), "worker".into()))
        .unwrap();
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(executor);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (handle, shell) = test_cx.update(|cx| {
        gpui_kit::open_window(gpui::WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| AppShell::new(window, cx, launch))
        })
        .unwrap()
    });
    let window = gpui::VisualTestContext::from_window(handle, test_cx).into_mut();
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Test project".into(), true, cx);
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell.snapshot.seats.iter().any(|item| item.seat == seat)
        })
        .await;
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(800.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.ui.roster.wide_sidebar_visibility = crate::shell::WideSidebarVisibility::Visible;
            assert!(matches!(
                shell
                    .host_runtime_data()
                    .unwrap()
                    .provider_recovery_status(),
                hull_runtime::ProviderRecoveryStatus::NoRoute
            ));
            shell.open_settings(window, cx);
            shell
                .settings_view
                .as_ref()
                .unwrap()
                .update(cx, |view, cx| {
                    view.select_page(crate::settings_view::SettingsPage::Shortcuts, cx);
                });
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Show keymap file in Finder"))
        },
    )
    .await;
    let chat = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            assert!(shell.return_from_settings(window, cx));
            let sidebar = shell.sidebar.clone();
            shell.on_sidebar_event(
                &sidebar,
                &crate::sidebar::SidebarEvent::OpenSeat(seat),
                window,
                cx,
            );
            shell.seat_view.clone().unwrap()
        })
    });
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let latest_run = || {
        host.executor()
            .block_on(host.runtime.latest_run_for_seat(Some(project), seat))
            .unwrap()
    };
    assert!(latest_run().is_none(), "the fixture starts without a run");
    let (_subscription, sends) =
        window.update(|_, cx| crate::seat_view::tests::observe_composer_send(&chat, cx));
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this draft");
    let is_connect = |item: &gpui_kit::base::test_support::ElementSnapshot| {
        item.label() == Some("Connect a provider")
            && item.visible()
            && item
                .path()
                .contains(&gpui::ElementId::from("seat-chat.composer"))
    };
    let connect = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(is_connect),
    )
    .await;
    assert!(window.update(|_, cx| {
        let shell = shell.read(cx);
        shell.destination == crate::shell::AppDestination::Seats
            && shell.seat_view.as_ref() == Some(&chat)
    }));
    let button = connect.iter().find(|item| is_connect(item)).unwrap();
    window.simulate_click(button.bounds().center(), Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Add provider") && item.visible())
        },
    )
    .await;
    let back = window
        .debug_bounds("settings-back")
        .expect("the wide Settings sidebar is mounted");
    window.simulate_click(back.center(), Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.value() == Some("Keep this draft") && item.visible())
        },
    )
    .await;
    assert!(window.update(|_, cx| {
        let shell = shell.read(cx);
        shell.destination == crate::shell::AppDestination::Seats
            && shell.seat_view.as_ref() == Some(&chat)
    }));
    assert_eq!(sends.load(Ordering::SeqCst), 0);
    assert!(latest_run().is_none(), "the round trip starts no run");
}

#[gpui::test]
async fn disconnected_no_project_hull_chat_attaches_and_continues_locally(
    test_cx: &mut gpui::TestAppContext,
) {
    first_run_local_chat(test_cx, "ollama", true).await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The first-run action, held descriptor and exact Runtime completion are one journey."
)]
async fn first_reply_settles_after_a_held_host_descriptor_is_released(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    wait_for_disconnected_hull(&shell, window).await;
    open_provider_settings(&shell, window).await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = serve_two_replies(listener.try_clone().unwrap());
    write_local_route(root.path(), &listener, "ollama", true);
    super::emit_connection_completion(window, &shell);
    let (chat, host) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.hull_conversation.clone().unwrap(),
            shell.host_runtime_data().unwrap(),
        )
    });
    let transcript = window.update(|_, cx| crate::seat_view::tests::transcript(chat.read(cx)));
    window
        .condition(&transcript, |view, _| {
            let state = crate::transcript::tests::diagnostic(view, Some(FIRST_REPLY));
            state.contains("history=Loaded")
                && state.contains("pending_refresh=false")
                && state.contains("reload_pending=false")
                && state.contains("load_active=false")
                && state.contains("page_loading=false")
        })
        .await;
    let seat = host.hull_seat_id();
    let mut changes = host.subscribe_changes();
    let (observed, release) = crate::transcript::tests::hold_descriptor_read((None, seat));
    let (send_subscription, send_events) =
        window.update(|_, cx| crate::seat_view::tests::observe_composer_send(&chat, cx));
    type_message(window, &chat, FIRST_PROMPT);
    let click = click_send_button(&shell, window).await;
    let timeout = window.executor().timer(Duration::from_secs(5));
    let outcome = match futures_util::future::select(Box::pin(observed), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Ok(()), _)) => None,
        futures_util::future::Either::Left((Err(_), _)) => Some("sender_closed"),
        futures_util::future::Either::Right(_) => Some("timer_won"),
    };
    if let Some(category) = outcome {
        let phase = server.phase.load(Ordering::SeqCst);
        let mut run = None;
        let mut completed = false;
        let mut lagged = false;
        let mut closed = false;
        let mut scan_limit = true;
        for _ in 0..256 {
            match changes.try_recv() {
                Ok(hull_runtime::RuntimeChange::Run(event))
                    if event.project.is_none() && event.owner == seat =>
                {
                    if event.state == Some(hull_core::RunState::Running) {
                        run = Some(event.run);
                    } else if event.state == Some(hull_core::RunState::Completed)
                        && run == Some(event.run)
                    {
                        completed = true;
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                    closed = true;
                    scan_limit = false;
                    break;
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                    scan_limit = false;
                    break;
                }
            }
        }
        let submission = window
            .update(|_, cx| crate::seat_view::tests::submission_diagnostic(chat.read(cx), cx));
        let summary = window.update(|_, cx| {
            crate::transcript::tests::diagnostic(transcript.read(cx), Some(FIRST_REPLY))
        });
        panic!(
            "host descriptor gate failed: {category}; phase={phase}; running_observed={}; matching_completed={completed}; lagged={lagged}; closed={closed}; scan_limit={scan_limit}; composer_send_events={}; click={}; submission={submission}; transcript={summary}",
            run.is_some(),
            send_events.load(Ordering::Relaxed),
            click.details
        );
    }
    drop(send_subscription);
    let completed = async {
        let mut started = None;
        loop {
            match changes.recv().await {
                Ok(hull_runtime::RuntimeChange::Run(event))
                    if event.project.is_none() && event.owner == seat =>
                {
                    if event.state == Some(hull_core::RunState::Running) {
                        started = Some(event.run);
                    } else if event.state == Some(hull_core::RunState::Completed)
                        && started == Some(event.run)
                    {
                        break true;
                    }
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break false,
            }
        }
    };
    let timeout = window.executor().timer(Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(completed), Box::pin(timeout)).await,
            futures_util::future::Either::Left((true, _))
        ),
        "the same host run completed while the descriptor was held"
    );
    window.update(|_, cx| {
        assert!(
            crate::transcript::tests::settled_copy_target(transcript.read(cx), FIRST_REPLY)
                .is_none()
        )
    });
    // The held descriptor read can already have been cancelled by a newer refresh (dropping its
    // receiver), in which case there is nothing left to release.
    let _release_result = release.send(());
    wait_for_reply(window, &transcript, &server, FIRST_REPLY).await;
}

#[gpui::test]
async fn keyless_ollama_first_run_sends_and_continues(test_cx: &mut gpui::TestAppContext) {
    first_run_local_chat(test_cx, "ollama", false).await;
}

#[gpui::test]
async fn keyless_lm_studio_first_run_sends_and_continues(test_cx: &mut gpui::TestAppContext) {
    first_run_local_chat(test_cx, "lmstudio", false).await;
}

async fn first_run_local_chat(test_cx: &mut gpui::TestAppContext, preset: &str, keyed: bool) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    wait_for_disconnected_hull(&shell, window).await;
    open_provider_settings(&shell, window).await;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = serve_two_replies(listener.try_clone().unwrap());
    write_local_route(root.path(), &listener, preset, keyed);
    super::emit_connection_completion(window, &shell);

    let (chat, host) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.hull_conversation.clone().unwrap(),
            shell.host_runtime_data().unwrap(),
        )
    });
    let transcript = window.update(|_, cx| crate::seat_view::tests::transcript(chat.read(cx)));
    let seat = host.hull_seat_id();
    let mut changes = host.subscribe_changes();
    let send_event_observer = (preset == "ollama")
        .then(|| window.update(|_, cx| crate::seat_view::tests::observe_composer_send(&chat, cx)));
    type_message(window, &chat, FIRST_PROMPT);
    let click = click_send_button(&shell, window).await;
    let first_reply = wait_for_reply(window, &transcript, &server, FIRST_REPLY);
    if let Err(error) = std::panic::AssertUnwindSafe(first_reply)
        .catch_unwind()
        .await
    {
        let evidence = window
            .update(|_, cx| first_reply_failure_evidence(chat.read(cx), cx, seat, &mut changes));
        let send_event_count = send_event_observer
            .as_ref()
            .map(|(_, count)| count.load(Ordering::Relaxed));
        eprintln!(
            "first-response failure evidence: {evidence}; composer_send_events={send_event_count:?}; click_disabled={:?}; click={}",
            click.disabled, click.details
        );
        std::panic::resume_unwind(error);
    }
    drop(send_event_observer);
    finish_local_chat(window, &shell, &chat, &transcript, server).await;
}

async fn finish_local_chat(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
    transcript: &gpui::Entity<crate::transcript::TranscriptView>,
    server: LocalServer,
) {
    let summary = window.update(|_, cx| {
        crate::transcript::tests::diagnostic(transcript.read(cx), Some(FIRST_REPLY))
    });
    assert!(
        summary.contains("durable_match=true")
            && summary.contains("matched_page_loaded=true")
            && summary.contains("settled=true")
    );
    assert!(!summary.contains(FIRST_REPLY));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Not now"))
        );
    });
    type_message(window, chat, SECOND_PROMPT);
    let _click = click_send_button(shell, window).await;
    wait_for_reply(window, transcript, &server, SECOND_REPLY).await;

    let (requests, phase) = server.finish();
    assert_eq!(phase, 8, "both responses were written");
    assert_first_request(&requests[0]);
    assert_second_request_continues(&requests[1]);
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none(), "Hull remains project-free");
        assert_eq!(
            shell.destination,
            crate::shell::AppDestination::HullConversation
        );
    });
}

fn first_reply_failure_evidence(
    chat: &crate::seat_view::SeatView,
    cx: &gpui::App,
    seat: hull_core::SeatId,
    changes: &mut tokio::sync::broadcast::Receiver<hull_runtime::RuntimeChange>,
) -> String {
    let submission = crate::seat_view::tests::submission_diagnostic(chat, cx);
    let mut matching_running = 0;
    let mut changes_lagged = 0_u64;
    let mut changes_closed = false;
    let mut changes_scan_limit_reached = true;
    for _ in 0..64 {
        match changes.try_recv() {
            Ok(hull_runtime::RuntimeChange::Run(event))
                if event.project.is_none()
                    && event.owner == seat
                    && event.state == Some(hull_core::RunState::Running) =>
            {
                matching_running += 1;
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(count)) => {
                changes_lagged = changes_lagged.saturating_add(count);
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                changes_closed = true;
                changes_scan_limit_reached = false;
                break;
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                changes_scan_limit_reached = false;
                break;
            }
        }
    }
    format!(
        "{submission}; matching_running={matching_running}; changes_lagged={changes_lagged}; changes_closed={changes_closed}; changes_scan_limit_reached={changes_scan_limit_reached}"
    )
}

async fn wait_for_disconnected_hull(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) {
    std::panic::AssertUnwindSafe(window.condition(shell, |shell, _| {
        shell.destination_restore_finished && shell.hull_conversation.is_some()
    }))
    .catch_unwind()
    .await
    .unwrap_or_else(|_| panic!("first-run startup did not reach Hull chat"));
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        },
    )
    .await;
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Send message"))
    );
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none());
        assert!(matches!(
            shell
                .host_runtime_data()
                .unwrap()
                .provider_recovery_status(),
            hull_runtime::ProviderRecoveryStatus::NoRoute
                | hull_runtime::ProviderRecoveryStatus::CredentialsMissing { .. }
        ));
    });
}

async fn open_provider_settings(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) {
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        },
    )
    .await;
    let button = snapshots
        .iter()
        .find(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        .unwrap()
        .bounds();
    window.simulate_click(button.center(), Modifiers::default());
    std::panic::AssertUnwindSafe(window.condition(shell, |shell, _| {
        shell.destination == crate::shell::AppDestination::Settings
    }))
    .catch_unwind()
    .await
    .unwrap_or_else(|_| {
        let evidence = snapshots
            .iter()
            .filter(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
            .map(|item| {
                format!(
                    "path={:?}, visible={}, disabled={:?}, bounds={:?}",
                    item.path(),
                    item.visible(),
                    item.disabled(),
                    item.bounds()
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        panic!("provider recovery did not open Settings; Connect targets: {evidence}")
    });
}

fn write_local_route(root: &std::path::Path, listener: &TcpListener, preset: &str, keyed: bool) {
    let mut route = serde_json::json!({
        "default_route": "local",
        "routes": [{
            "id": "local",
            "provider_id": preset,
            "provider": "chat_completions",
            "preset": preset,
            "endpoint": format!("http://{}/v1", listener.local_addr().unwrap()),
            "model": "llama3.2:latest"
        }]
    });
    if keyed {
        route["routes"][0]["api_key_env"] = "PATH".into();
    }
    std::fs::write(
        hull_runtime::host_provider_routes_path(root),
        serde_json::to_vec(&route).unwrap(),
    )
    .unwrap();
}

struct SendClickEvidence {
    disabled: Option<bool>,
    details: String,
}

async fn click_send_button(
    shell: &gpui::Entity<AppShell>,
    window: &mut gpui::VisualTestContext,
) -> SendClickEvidence {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (target, status, before) = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let targets = gpui_kit::base::test_support::snapshots(window);
            let target = targets
                .iter()
                .find(|item| item.label() == Some("Send message"))
                .map(|item| {
                    (
                        item.bounds().center(),
                        item.disabled(),
                        format!("{:?}", item.path()),
                    )
                });
            let status = shell
                .read(cx)
                .host_runtime_data()
                .map(|data| data.provider_recovery_status());
            (
                target,
                status,
                send_target_snapshot_summary(window, &targets),
            )
        });
        if let Some((position, disabled, selected_path)) = target {
            window.simulate_click(position, Modifiers::default());
            return SendClickEvidence {
                disabled,
                details: format!(
                    "selected_path={selected_path}; center={position:?}; pre_click={before}"
                ),
            };
        }
        assert!(
            Instant::now() < deadline,
            "Send remains unavailable; provider status: {status:?}"
        );
        window.run_until_parked();
        window.executor().timer(Duration::from_millis(16)).await;
    }
}

fn send_target_snapshot_summary(
    window: &gpui::Window,
    snapshots: &[gpui_kit::base::test_support::ElementSnapshot],
) -> String {
    let viewport = gpui::Bounds::new(Default::default(), window.viewport_size());
    let mut targets: Vec<_> = snapshots
        .iter()
        .filter(|item| item.label() == Some("Send message"))
        .map(|item| {
            format!(
                "path={:?}, visible={}, bounds={:?}, clipped={:?}, center={:?}, disabled={:?}",
                item.path(),
                item.visible(),
                item.bounds(),
                item.bounds().intersect(&viewport),
                item.bounds().center(),
                item.disabled(),
            )
        })
        .collect();
    targets.sort();
    format!("viewport={viewport:?}; targets={targets:?}")
}

fn type_message(
    window: &mut gpui::VisualTestContext,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
    prompt: &str,
) {
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input(prompt);
}

async fn wait_for_reply(
    window: &mut gpui::VisualTestContext,
    transcript: &gpui::Entity<crate::transcript::TranscriptView>,
    server: &LocalServer,
    reply: &'static str,
) {
    std::panic::AssertUnwindSafe(window.condition(transcript, move |transcript, _| {
        crate::transcript::tests::settled_copy_target(transcript, reply).is_some()
    }))
    .catch_unwind()
    .await
    .unwrap_or_else(|error| {
        let summary = window
            .update(|_, cx| crate::transcript::tests::diagnostic(transcript.read(cx), Some(reply)));
        eprintln!("fixture transcript condition failed: {summary}");
        server.report_condition_failure(error)
    });
}

struct LocalServer {
    phase: Arc<AtomicUsize>,
    failure_phase: AtomicUsize,
    condition_failure_state: AtomicUsize,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<Vec<Value>>>,
}

impl LocalServer {
    fn report_condition_failure(&self, error: Box<dyn std::any::Any + Send>) -> ! {
        let finished = self.thread.as_ref().is_some_and(JoinHandle::is_finished);
        self.failure_phase
            .store(self.phase.load(Ordering::SeqCst), Ordering::SeqCst);
        self.condition_failure_state
            .store(if finished { 1 } else { 2 }, Ordering::SeqCst);
        std::panic::resume_unwind(error)
    }

    fn join_on_drop(&mut self) -> Option<bool> {
        let failed = self.thread.take()?.join().is_err();
        let phase = self.failure_phase.load(Ordering::SeqCst);
        match self.condition_failure_state.load(Ordering::SeqCst) {
            1 => eprintln!(
                "fixture condition failed: phase={phase}; server finished; join {}",
                if failed { "panicked" } else { "returned" }
            ),
            2 => eprintln!(
                "fixture condition failed: phase={phase}; server unfinished; join {} (timing ambiguous)",
                if failed { "panicked" } else { "returned" }
            ),
            _ => {}
        }
        Some(failed)
    }

    fn finish(mut self) -> (Vec<Value>, usize) {
        let requests = self.thread.take().unwrap().join().unwrap();
        (requests, self.phase.load(Ordering::SeqCst))
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        // The server may already have served both replies and exited.
        self.stop.send(()).ok();
        if self.join_on_drop() == Some(true) && !std::thread::panicking() {
            panic!("local fixture server failed");
        }
    }
}

#[test]
fn condition_failure_reports_a_server_that_already_panicked() {
    let (stop, _stopped) = mpsc::channel();
    let thread = std::thread::spawn(|| -> Vec<Value> { panic!("fixed fixture failure") });
    let mut server = LocalServer {
        phase: Arc::new(AtomicUsize::new(2)),
        failure_phase: AtomicUsize::new(0),
        condition_failure_state: AtomicUsize::new(0),
        stop,
        thread: Some(thread),
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while !server.thread.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < deadline, "fixture server did not finish");
        std::thread::yield_now();
    }
    let condition_panic = std::panic::catch_unwind(|| panic!("fixed predicate failure"));
    let error = condition_panic.unwrap_err();
    let propagated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        server.report_condition_failure(error)
    }));
    assert_eq!(
        propagated.unwrap_err().downcast_ref::<&str>(),
        Some(&"fixed predicate failure")
    );
    assert_eq!(server.condition_failure_state.load(Ordering::SeqCst), 1);
    assert_eq!(server.failure_phase.load(Ordering::SeqCst), 2);
    assert_eq!(server.join_on_drop(), Some(true));
}

fn accept_fixture_socket(listener: &TcpListener) -> std::io::Result<std::net::TcpStream> {
    let (socket, _) = listener.accept()?;
    socket.set_nonblocking(false)?;
    Ok(socket)
}

#[test]
fn accepted_fixture_socket_can_wait_for_delayed_client_data() {
    use std::os::fd::AsRawFd as _;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut socket = loop {
        match accept_fixture_socket(&listener) {
            Ok(socket) => break socket,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::yield_now();
            }
            Err(error) => panic!("fixture accept failed: {error}"),
        }
    };
    // SAFETY: F_GETFL inspects the live socket without changing it.
    let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(flags & libc::O_NONBLOCK, 0);
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (done, completed) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut byte = [0];
        done.send(socket.read(&mut byte).map(|count| (count, byte[0])))
            .unwrap();
    });
    let early = completed.recv_timeout(Duration::from_millis(250));
    client.write_all(b"x").unwrap();
    let waited = matches!(early, Err(mpsc::RecvTimeoutError::Timeout));
    let result = match early {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            completed.recv_timeout(Duration::from_secs(3)).unwrap()
        }
        Err(error) => panic!("fixture reader ended without a result: {error}"),
    };
    reader.join().unwrap();
    assert!(waited, "reader returned before client data");
    assert_eq!(result.unwrap(), (1, b'x'));
}

fn serve_two_replies(listener: TcpListener) -> LocalServer {
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = mpsc::channel();
    let phase = Arc::new(AtomicUsize::new(0));
    let server_phase = phase.clone();
    let thread = std::thread::spawn(move || {
        let mut requests = Vec::with_capacity(2);
        for (index, response) in [FIRST_REPLY, SECOND_REPLY].into_iter().enumerate() {
            // Each reply uses four phases: accepting, accepted, request read, response written.
            let base = index * 4;
            server_phase.store(base + 1, Ordering::SeqCst);
            let mut socket = loop {
                match accept_fixture_socket(&listener) {
                    Ok(socket) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if stopped.recv_timeout(Duration::from_millis(20)).is_ok() {
                            return requests;
                        }
                    }
                    Err(error) => panic!("local fixture accept failed: {error}"),
                }
            };
            server_phase.store(base + 2, Ordering::SeqCst);
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            requests.push(read_request(&mut socket));
            server_phase.store(base + 3, Ordering::SeqCst);
            write_response(&mut socket, response);
            server_phase.store(base + 4, Ordering::SeqCst);
        }
        requests
    });
    LocalServer {
        phase,
        failure_phase: AtomicUsize::new(0),
        condition_failure_state: AtomicUsize::new(0),
        stop,
        thread: Some(thread),
    }
}

fn write_response(socket: &mut std::net::TcpStream, response: &str) {
    let chunk = serde_json::json!({
        "id": "fixture",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "fixture",
        "choices": [{"index": 0, "delta": {"content": response}, "finish_reason": null}]
    });
    let finish = serde_json::json!({
        "id": "fixture",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "fixture",
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
    });
    let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    write!(
        socket,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn assert_first_request(request: &Value) {
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == FIRST_PROMPT })
    );
}

fn assert_second_request_continues(request: &Value) {
    let messages = request["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == FIRST_PROMPT })
    );
    assert!(
        messages
            .iter()
            .any(|message| { message["role"] == "assistant" && message["content"] == FIRST_REPLY })
    );
    assert!(
        messages
            .iter()
            .any(|message| { message["role"] == "user" && message["content"] == SECOND_PROMPT })
    );
}
