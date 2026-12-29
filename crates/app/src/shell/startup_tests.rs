use super::AppShell;
use crate::seat_view::tests::{provider_recovery_id, settle_toasts};

mod tests;
use gpui::AppContext as _;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

#[cfg(unix)]
pub(super) fn controlled_shell(root: &Path, body: &str) -> std::path::PathBuf {
    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -i ] && [ \"$3\" = -c ] || exit 9\nshift\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    shell
}

#[cfg(windows)]
pub(super) fn controlled_shell(_root: &Path, _body: &str) -> std::path::PathBuf {
    std::env::var_os("COMSPEC")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("cmd.exe"))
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
        #[cfg(windows)]
        inherited_shell_environment: {
            let mut inherited = hull_runtime::startup_shell_inputs().1;
            inherited.push(("USERPROFILE".into(), root.as_os_str().to_owned()));
            inherited.push(("HOME".into(), root.as_os_str().to_owned()));
            inherited
        },
        #[cfg(unix)]
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("SHELL".into(), "/bin/sh".into()),
        ],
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
        settle_toasts(window);
        let retry = wait_for_provider_notice_rendered(window, &view)
            .await
            .into_iter()
            .find(|item| {
                item.label() == Some("Try again") && item.role() == Some(gpui::Role::Button)
            })
            .expect("provider recheck button");
        let previous = window.update(|_, cx| provider_recovery_id(chat.read(cx)));
        window.simulate_click(retry.bounds().center(), gpui::Modifiers::default());
        // A fast retry can finish before GPUI draws the busy button.
        crate::notification_test_support::wait_for_view(
            window,
            &chat,
            std::time::Duration::from_secs(5),
            |chat, _| !std::rc::Rc::ptr_eq(&previous, &provider_recovery_id(chat)),
        )
        .await;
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
    settle_toasts(window);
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
