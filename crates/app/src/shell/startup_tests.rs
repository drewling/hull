use super::AppShell;
use gpui::Modifiers;
use std::{os::unix::fs::PermissionsExt, path::Path};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real provider settings round trip from the mounted New Work sheet."
)]
async fn new_work_connect_only_opens_settings(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = hull_core::ProjectId::new();
    executor
        .block_on(runtime.create_project(
            hull_core::CommandId::new(),
            project,
            "Project".into(),
            root.path().to_path_buf(),
        ))
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Project",
        root.path().to_path_buf(),
    );
    assert_eq!(
        data.host_data()
            .provider_connection_options()
            .unwrap()
            .len(),
        2
    );
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        AppShell::new(
            window,
            cx,
            crate::launch::AppLaunch {
                data_dir: None,
                shell_path: None,
                inherited_shell_environment: Vec::new(),
                fixture: Some(crate::view_model::fixture_snapshot(
                    crate::view_model::CaptureState::NoSeats,
                )),
            },
        )
    });
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.open_new_work(window, cx);
        })
    });
    window.simulate_input("Keep this draft");
    let composer = window.update(|_, cx| shell.read(cx).new_work.clone().unwrap());
    window
        .condition(&composer, |composer, _| {
            composer.palette_start_reason() == Some("Check provider settings")
        })
        .await;
    let recovery = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Connect"))
            .expect("New Work Connect action")
            .bounds()
    });
    window.simulate_click(recovery.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(shell.read(cx).destination, super::AppDestination::Settings);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label == "Waiting…" || label.contains("Waiting for browser"))
        }));
    });
    assert!(!root.path().join("provider-auth.json").exists());
}

#[gpui::test]
fn new_work_close_restores_focus_only_once(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = hull_runtime::Runtime::new(
        hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = hull_core::ProjectId::new();
    let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
        runtime,
        executor.handle().clone(),
        project,
        "Focus test",
        root.path().to_path_buf(),
    );
    let (shell, window) = test_cx.add_window_view(|window, cx| {
        AppShell::new(
            window,
            cx,
            crate::launch::AppLaunch {
                data_dir: None,
                shell_path: None,
                inherited_shell_environment: Vec::new(),
                fixture: Some(crate::view_model::fixture_snapshot(
                    crate::view_model::CaptureState::NoSeats,
                )),
            },
        )
    });
    let composer = window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.initialize_new_work(window, cx);
            shell.focus_handle.focus(window, cx);
            shell.remember_new_work_focus(window, cx);
            let composer = shell.new_work.clone().unwrap();
            composer.update(cx, |composer, cx| {
                composer.open_for_project(project, "Focus test", window, cx);
            });
            composer
        })
    });
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        assert!(!composer.read(cx).is_open());
        assert!(shell.read(cx).focus_handle.is_focused(window));
        let focus = shell.read(cx).main_content_focus.clone();
        focus.focus(window, cx);
        composer.update(cx, |composer, cx| composer.close(cx));
    });
    window.update(|window, cx| {
        assert!(shell.read(cx).main_content_focus.is_focused(window));
    });
}

fn controlled_shell(root: &Path, body: &str) -> std::path::PathBuf {
    let shell = root.join("login-shell");
    std::fs::write(
        &shell,
        format!("#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -c ] || exit 9\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    shell
}

fn failed_login_launch(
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

#[gpui::test]
async fn first_folder_picker_keeps_hull_chat_open(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("first-project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, cx| {
            shell.destination_restore_finished
                && shell.sidebar.read(cx).has_no_projects()
                && shell.hull_conversation.is_some()
        })
        .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    verify_provider_controls(window, &shell, &chat).await;
    window.simulate_keystrokes("shift-tab");
    window.simulate_keystrokes("enter");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|_| None);
    window
        .condition(&shell, |shell, _| shell.project_picker_task.is_none())
        .await;
    assert_composer_focused(window, "focus returns to Hull composer after cancelling");
    window.simulate_keystrokes("shift-tab");
    window.simulate_keystrokes("enter");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![folder])
    });
    window
        .condition(&shell, |shell, _| shell.project_picker_task.is_none())
        .await;
    assert_composer_focused(
        window,
        "focus returns to Hull composer after the picker closes",
    );
    window
        .condition(&shell, |shell, cx| {
            !shell.sidebar.read(cx).projects().is_empty() && shell.project_command_task.is_none()
        })
        .await;
    assert_first_project_in_hull(window, &shell);
    window
        .condition(&chat, |chat, cx| !chat.showing_open_folder(cx))
        .await;
}

fn assert_first_project_in_hull(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
) {
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, super::AppDestination::HullConversation);
        assert_eq!(shell.sidebar.read(cx).projects().len(), 1);
    });
}

async fn verify_provider_controls(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    let provider_button =
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let snapshots = gpui_kit::base::test_support::snapshots(window);
            assert!(snapshots.iter().any(|s| s.label().is_some_and(
                |label| label == "Add a project folder so Hull has somewhere to work."
            )));
            assert!(
                snapshots
                    .iter()
                    .any(|s| s.label().is_some_and(|label| label == "Connect")),
                "provider recovery offers one Connect action beside Open folder"
            );
            assert!(
                snapshots
                    .iter()
                    .any(|s| s.label().is_some_and(|label| label == "Open folder")),
                "Open folder action in Hull chat"
            );
            snapshots
                .iter()
                .find(|s| s.label().is_some_and(|label| label == "Connect"))
                .expect("Connect action")
                .bounds()
        });
    window.simulate_click(provider_button.center(), Modifiers::default());
    window
        .condition(shell, |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    return_to_hull_chat(window, shell, chat).await;
    verify_provider_keyboard(window, shell, chat).await;
}

async fn verify_provider_keyboard(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .find(|s| s.label().is_some_and(|label| label == "Open folder"))
                .and_then(|s| s.focused()),
            Some(true)
        );
    });
    window.simulate_keystrokes("shift-tab");
    window.simulate_keystrokes("enter");
    window
        .condition(shell, |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    return_to_hull_chat(window, shell, chat).await;
}

async fn return_to_hull_chat(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    window.update(|window, cx| {
        let returned = shell.update(cx, |shell, cx| shell.return_from_settings(window, cx));
        assert!(
            returned,
            "Settings should retain the Hull chat return destination"
        );
    });
    window
        .condition(shell, |shell, _| {
            shell.destination == super::AppDestination::HullConversation
        })
        .await;
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
}

fn assert_composer_focused(window: &mut gpui::VisualTestContext, message: &str) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let focused = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label == "Message Hull")
            })
            .and_then(|snapshot| snapshot.focused());
        assert_eq!(focused, Some(true), "{message}");
    });
}

fn scratch_launch(root: &Path, shell: &Path) -> crate::launch::AppLaunch {
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        shell_path: Some(shell.to_owned()),
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("SHELL".into(), "/bin/sh".into()),
        ],
        fixture: None,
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
                        .is_some_and(|label| label == hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE)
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
    let (view, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    let snapshots = wait_for_provider_notice_rendered(window, &view).await;
    assert!(
        snapshots.iter().any(|snapshot| {
            snapshot.visible()
                && snapshot
                    .label()
                    .is_some_and(|label| label == hull_runtime::PROVIDER_CHECK_FAILED_MESSAGE)
        }),
        "Hull chat visibly reports that provider settings are unavailable"
    );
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
    assert_eq!(std::fs::read(route_path).unwrap(), b"{");
}

#[gpui::test]
async fn failed_login_details_start_collapsed_and_expand_on_request(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf x >> \"$HOME/attempts\"; printf private-shell-output >&2; exit 7",
    );
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let details_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label == "Hull couldn't start its agents.")
        }));
        assert!(!snapshots.iter().any(|item| {
            item.label().is_some_and(|label| {
                label.contains("login shell environment") || label.contains("private-shell-output")
            })
        }));
        snapshots
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Show details"))
            .expect("collapsed details action")
            .bounds()
    });
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"x");
    window.simulate_click(details_bounds.center(), Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label == "Hull could not load your login shell environment.")
        }));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Hide details"))
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("private-shell-output"))
        }));
    });
}

#[gpui::test]
async fn failed_login_retry_runs_again_and_collapses_details(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell = controlled_shell(
        root.path(),
        "printf x >> \"$HOME/attempts\"; printf private-shell-output >&2; exit 7",
    );
    let launch = failed_login_launch(test_cx, root.path(), &shell);
    let (view, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    let details_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Show details"))
            .expect("collapsed details action")
            .bounds()
    });
    window.simulate_click(details_bounds.center(), Modifiers::default());
    let retry_bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        snapshots
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Retry"))
            .expect("visible retry action")
            .bounds()
    });
    window.simulate_click(retry_bounds.center(), Modifiers::default());
    window
        .condition(&view, |view, _| view.runtime_bootstrap_task.is_none())
        .await;
    assert_eq!(std::fs::read(root.path().join("attempts")).unwrap(), b"xx");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Show details"))
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.contains("login shell environment"))
        }));
    });
}
