use super::AppShell;

mod tests;
use gpui::{AppContext as _, Modifiers};
use std::path::Path;

#[cfg(unix)]
pub(super) fn controlled_shell(root: &Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    shell
}

#[cfg(windows)]
pub(super) fn controlled_shell(_root: &Path, _body: &str) -> std::path::PathBuf {
    hull_runtime::startup_shell_inputs()
        .0
        .expect("Windows startup shell")
}

fn initialized_scratch_launch(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> crate::launch::AppLaunch {
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.join("keymap.json"),
        ));
    });
    scratch_launch(root, shell)
}

pub(super) fn mount_shell_with_toasts(
    test_cx: &mut gpui::TestAppContext,
    launch: crate::launch::AppLaunch,
) -> (gpui::Entity<AppShell>, &mut gpui::VisualTestContext) {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    (shell, window)
}

fn failed_login_launch(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> crate::launch::AppLaunch {
    let launch = initialized_scratch_launch(test_cx, root, shell);
    #[cfg(windows)]
    let launch = {
        let mut launch = launch;
        launch
            .inherited_shell_environment
            .push(("USERPROFILE".into(), "relative-profile".into()));
        launch
    };
    launch
}

#[gpui::test]
fn failed_rename_shows_a_top_toast_and_keeps_the_draft(test_cx: &mut gpui::TestAppContext) {
    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    let project = hull_core::ProjectId::new();
    let intent = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_host = None;
            shell.runtime_data = None;
            shell.rename_project(project, window, cx);
            shell.rename_input.update(cx, |input, cx| {
                input.set_value("First name", window, cx);
            });
            let intent = shell.rename_dialog.as_ref().unwrap().1.clone();
            shell.save_project_rename(project, &intent, cx);
            intent
        })
    });
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(window.has_toast::<super::project_rename::ProjectRenameToast>(cx));
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.rename_input.read(cx).value().as_ref(), "First name");
            shell.cancel_project_rename(project, &intent, cx).unwrap();
        });
    });
    window.run_until_parked();
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        assert!(window.toasts(cx).is_empty());
    });
}

#[gpui::test]
async fn reset_notice_confirms_the_backup_without_exposing_its_name(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    database
        .execute_batch("CREATE TABLE old_data (value TEXT); PRAGMA user_version = 2147483647;")
        .unwrap();
    drop(database);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (_shell, window) = mount_shell_with_toasts(test_cx, launch);
    let message = "Previous data saved as backup.";
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some(message))
        },
    )
    .await;
    assert!(root.path().join("hull.sqlite.v2147483647.bak").is_file());
}

#[gpui::test]
fn persistent_toast_retry_and_dismiss_are_keyboard_reachable(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    use gpui::{px, size};
    use std::time::Duration;

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.simulate_resize(size(px(800.), px(320.)));
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        window.push_toast(
            Notice::error()
                .message("Could not refresh")
                .action(|_, _| crate::theme::toast_retry("persistent-keyboard-retry"))
                .with_dismiss("persistent-keyboard-dismiss"),
            cx,
        );
        window.draw(cx).clear(cx);
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    for label in ["Retry", "Dismiss"] {
        assert!(
            (0..32).any(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| item.label() == Some(label) && item.focused() == Some(true))
                })
            }),
            "{label} is keyboard reachable"
        );
    }
}

fn emit_connection_completion(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) {
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
        let settings = shell.read(cx).settings_view.clone().unwrap();
        settings.update(cx, |_, cx| {
            cx.emit(crate::settings_view::SettingsEvent::ProviderChanged);
            cx.emit(crate::settings_view::SettingsEvent::ReturnToContext);
        });
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Seeds and reopens a real host before answering from the mounted global Inbox."
)]
async fn global_inbox_loads_questions_without_selecting_a_project(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::test_support;
    test_cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::routed_question_runtime_fixture();
    let decision = test_support::ask_routed_question(&data).answer.decision;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(executor);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let inbox = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(
            shell.runtime_data.is_none(),
            "no project should be selected"
        );
        shell.inbox.clone().expect("global Inbox from host")
    });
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
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let editor = window
        .debug_bounds("inbox-answer-editor")
        .expect("answer editor visible");
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("Keep");
    let answer = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Answer"))
            .expect("Answer button")
            .bounds()
    });
    window.simulate_click(answer.center(), gpui::Modifiers::default());
    window
        .condition(&inbox, |inbox, _| {
            !crate::decisions_view::tests::has_row(inbox, decision)
        })
        .await;
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(0)
        })
        .await;
}

#[gpui::test]
async fn adding_an_open_folder_selects_it_and_shows_a_notice(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("existing-project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let data = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let existing_project = hull_core::ProjectId::new();
    let project_root = folder.clone();
    assert_eq!(
        data.submit_project_command(move |runtime| async move {
            runtime
                .create_project(
                    existing_project,
                    "Existing project".to_owned(),
                    project_root,
                )
                .await
        })
        .await
        .unwrap(),
        hull_core::ProjectCreationOutcome::Created(existing_project)
    );
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.create_project_from_root(folder.clone(), cx)
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.project_command_task.is_none()
                && shell.destination == super::AppDestination::HullConversation
                && shell
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == existing_project)
                && shell
                    .portable_import_notice
                    .as_ref()
                    .is_some_and(|notice| notice.message == "This folder is already open.")
        })
        .await;
}

pub(super) fn scratch_launch(root: &Path, shell: &Path) -> crate::launch::AppLaunch {
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        #[cfg(windows)]
        install_managed: false,
        #[cfg(windows)]
        quick_entry: None,
        #[cfg(windows)]
        sendto_action: None,
        shell_path: Some(shell.to_owned()),
        inherited_shell_environment: crate::runtime_data::test_support::test_environment(root),
    }
}

async fn wait_for_provider_notice_rendered(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) -> Vec<gpui_kit::base::test_support::ElementSnapshot> {
    crate::notification_test_support::wait_for_view(
        window,
        shell,
        std::time::Duration::from_secs(5),
        |shell, _| {
            shell.hull_conversation.is_some()
                && shell.runtime_bootstrap_task.is_none()
                && shell.runtime_startup_error.is_none()
                && shell.runtime_host.as_ref().is_some_and(|host| {
                    matches!(
                        host.data().provider_recovery_status(),
                        hull_runtime::ProviderRecoveryStatus::Unavailable {
                            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
                        }
                    )
                })
        },
    )
    .await;
    // #3151 attempt 1: the old host-ready predicate passed before the notice rendered.
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.visible()
                    && snapshot
                        .label()
                        .is_some_and(|label| label == "Couldn’t check providers.")
            })
        },
    )
    .await
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises failed and successful rechecks with the same unsent draft."
)]
async fn invalid_provider_routes_keep_hull_chat_available_and_report_unavailable_settings(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let route_path = root.path().join("provider-routes.json");
    std::fs::write(&route_path, b"{").unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path(), &shell_path);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let view = slot.borrow().clone().expect("mounted shell");
    let snapshots = wait_for_provider_notice_rendered(window, &view).await;
    assert!(
        snapshots.iter().any(|snapshot| {
            snapshot.visible()
                && snapshot
                    .label()
                    .is_some_and(|label| label == "Couldn’t check providers.")
        }),
        "Hull chat visibly reports that provider settings are unavailable"
    );
    assert!(snapshots.iter().any(|item| {
        item.label() == Some("Welcome to Hull") && item.role() == Some(gpui::Role::Heading)
    }));
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Getting started guide"))
    );
    assert!(
        snapshots
            .iter()
            .any(|item| item.label() == Some("Message Hull"))
    );
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Connect a provider")
                && item.role() == Some(gpui::Role::Button))
    );
    let chat = window.update(|_, cx| view.read(cx).hull_conversation.clone().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this provider-check draft");
    for _ in 0..2 {
        let retry = wait_for_provider_notice_rendered(window, &view)
            .await
            .into_iter()
            .find(|item| {
                item.label() == Some("Try again") && item.role() == Some(gpui::Role::Button)
            })
            .expect("provider recheck button");
        window.simulate_click(retry.bounds().center(), gpui::Modifiers::default());
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| {
                    item.label() == Some("Try again")
                        && item.role() == Some(gpui::Role::Button)
                        && item.disabled() != Some(true)
                })
            },
        )
        .await;
    }
    window.simulate_keystrokes("enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.label() == Some("Message Hull")
            && item.value() == Some("Keep this provider-check draft")));
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_settings(window, cx));
        assert!(view.read(cx).settings_view.is_some());
    });
    let data = window.update(|_, cx| {
        view.read(cx)
            .runtime_host
            .as_ref()
            .expect("host is available")
            .data()
    });
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::Unavailable {
            reason: hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert_eq!(std::fs::read(&route_path).unwrap(), b"{");
    window.update(|window, cx| {
        view.update(cx, |shell, cx| shell.open_hull_conversation(window, cx));
    });
    let retry = wait_for_provider_notice_rendered(window, &view)
        .await
        .into_iter()
        .find(|item| item.label() == Some("Try again") && item.role() == Some(gpui::Role::Button))
        .expect("Retry is still available after returning from Settings");
    std::fs::write(&route_path, r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#).unwrap();
    window.simulate_click(retry.bounds().center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Send message") && item.disabled() != Some(true))
                && items.iter().any(|item| {
                    item.label() == Some("Message Hull")
                        && item.value() == Some("Keep this provider-check draft")
                })
                && items
                    .iter()
                    .any(|item| item.label() == Some("Welcome to Hull"))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t check providers."))
        },
    )
    .await;
}

fn competing_host() -> (tempfile::TempDir, crate::runtime_data::RuntimeHost) {
    let other = tempfile::tempdir().unwrap();
    let other_shell = controlled_shell(other.path(), "exec /bin/sh -c \"$3\"");
    let other_launch = scratch_launch(other.path(), &other_shell);
    let host = crate::runtime_data::RuntimeHost::start_at(
        other.path().to_owned(),
        other_shell,
        other_launch.inherited_shell_environment,
        tokio_util::sync::CancellationToken::new(),
    )
    .unwrap();
    (other, host)
}

#[gpui::test]
async fn startup_retry_keeps_visible_focus_when_host_mismatch_is_immediate(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Retry")),
    )
    .await;
    assert!((0..32).any(|_| {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Retry") && item.focused() == Some(true))
        })
    }));
    let failure = window.update(|_, cx| {
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
        view.read(cx).runtime_startup_error.clone().unwrap()
    });
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = view.read(cx);
        assert!(
            shell
                .runtime_startup_error
                .as_ref()
                .is_some_and(|current| !std::rc::Rc::ptr_eq(current, &failure)),
            "Retry must publish the immediate host mismatch"
        );
        assert!(shell.runtime_bootstrap_task.is_none());
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx).sidebar_toggle_focus.is_focused(window),
            "Retry must return focus to the sidebar toggle after immediate failure"
        );
    });
    let bounds = window
        .debug_bounds("sidebar-toggle")
        .expect("visible sidebar toggle");
    assert!(bounds.size.width > gpui::px(0.) && bounds.size.height > gpui::px(0.));
}

#[gpui::test]
async fn retained_startup_retry_does_not_retry_a_replacement_failure(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent};

    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    for (id, expire) in [(Some("runtime-bootstrap-retry"), false), (None, true)] {
        if expire {
            window.run_until_parked();
            let dismiss = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .find(|item| item.label() == Some("Dismiss"))
                    .expect("startup Dismiss")
                    .bounds()
                    .center()
            });
            window.simulate_click(dismiss, Modifiers::default());
            clock.advance_clock(std::time::Duration::from_secs(1));
            window.run_until_parked();
            window.update(|window, cx| {
                assert!(!gpui_component::WindowExt::has_active_dialog(window, cx));
            });
        }
        // The toast's Retry, then the composer's "Retry starting Hull" card once the toast is gone.
        let wanted = |item: &gpui_kit::base::test_support::ElementSnapshot| {
            item.visible()
                && match id {
                    Some(id) => item.path().last() == Some(&gpui::ElementId::from(id)),
                    None => item.label() == Some("Retry starting Hull"),
                }
        };
        let items = crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(&wanted),
        )
        .await;
        if id.is_none() {
            assert_eq!(
                items
                    .iter()
                    .filter(|item| item.label() == Some("Retry starting Hull"))
                    .count(),
                1,
                "startup recovery lives in the composer card only"
            );
        }
        let position = items
            .iter()
            .find(|item| wanted(item))
            .unwrap()
            .bounds()
            .center();
        window.update(|window, cx| {
            window.dispatch_event(
                MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |shell, cx| {
                let text = shell.runtime_startup_error.as_ref().unwrap().to_string();
                shell.runtime_startup_error = Some(text.into());
                cx.notify();
            });
            window.dispatch_event(
                MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            let shell = view.read(cx);
            assert!(
                shell.runtime_bootstrap_task.is_none(),
                "stale {id:?} must not retry a same-copy replacement"
            );
            assert!(
                shell.runtime_startup_toast_failure.is_some()
                    || shell.runtime_startup_toast_dismissed.is_some(),
                "stale Retry must not dismiss the current recovery"
            );
        });
    }
}

#[gpui::test]
async fn startup_failure_card_in_the_composer_retries_startup(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let failure = window.update(|_, cx| view.read(cx).runtime_startup_error.clone().unwrap());
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Retry starting Hull"))
        },
    )
    .await;
    let card = items
        .iter()
        .find(|item| item.label() == Some("Retry starting Hull"))
        .unwrap()
        .bounds()
        .center();
    window.simulate_click(card, Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.runtime_bootstrap_task.is_none()
                && view
                    .runtime_startup_error
                    .as_ref()
                    .is_some_and(|current| !std::rc::Rc::ptr_eq(current, &failure))
        })
        .await;
}

#[gpui::test]
async fn failed_startup_keeps_inbox_recovery_in_the_shared_toast(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(root.path(), "exit 7");
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    window.update(|window, cx| view.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Open Settings"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t start agents."))
        },
    )
    .await;
    for label in ["Retry", "Dismiss"] {
        assert!(items.iter().any(|item| item.label() == Some(label)));
    }
    let settings = items
        .iter()
        .find(|item| item.label() == Some("Open Settings"))
        .unwrap();
    let content = window.debug_bounds("inbox-runtime-content").unwrap();
    assert_eq!(
        settings.bounds().top(),
        content.top() + gpui::px(crate::theme::spacing::SM)
    );
}

#[gpui::test]
fn update_toast_about_button_opens_about(test_cx: &mut gpui::TestAppContext) {
    use std::{cell::Cell, rc::Rc, time::Duration};

    let clock = test_cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let opened = Rc::new(Cell::new(0));
    let updater = test_cx.update(|cx| {
        let opened = opened.clone();
        cx.on_action(move |_: &crate::ShowAbout, _| opened.set(opened.get() + 1));
        let updater = cx.new(|_| crate::updater::Updater::new(None));
        cx.set_global(crate::updater::UpdaterGlobal(updater.clone()));
        updater
    });
    let (_shell, window) = mount_shell_with_toasts(test_cx, launch);
    window.update(|window, _| window.activate_window());
    window.update(|_, cx| {
        updater.update(cx, |_, cx| {
            cx.emit(crate::updater::UpdaterEvent::Available("v9.9.9".into()));
        });
    });
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let about = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("About Hull"))
            .expect("update toast shows About Hull")
            .bounds()
            .center()
    });
    window.simulate_mouse_move(about, None, Modifiers::default());
    window.simulate_click(about, Modifiers::default());
    assert_eq!(opened.get(), 1, "About Hull opens from the update toast");
}
