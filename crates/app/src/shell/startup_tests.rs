use super::AppShell;

mod tests;
use gpui::Modifiers;
use std::{os::unix::fs::PermissionsExt, path::Path};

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

fn failed_login_launch(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> crate::launch::AppLaunch {
    initialized_scratch_launch(test_cx, root, shell)
}

#[gpui::test]
async fn provider_connection_completion_refreshes_open_hull_composer(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = failed_login_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Connect")),
    )
    .await;
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("draft stays here");
    let route_path = hull_runtime::host_provider_routes_path(root.path());
    let route = r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#;
    std::fs::write(&route_path, route).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Send message"))
        },
    )
    .await;
    std::fs::remove_file(&route_path).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Connect")),
    )
    .await;
    std::fs::write(&route_path, route).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Send message"))
        },
    )
    .await;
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
async fn learned_settings_works_without_a_selected_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_user_model(window, cx)));
    let host = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none());
        assert_eq!(shell.destination, super::AppDestination::Settings);
        shell.host_runtime_data().unwrap()
    });
    let wait_for_switch = |checked| {
        move |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
            items.iter().any(|item| {
                item.label() == Some("Learn from answers and overrides")
                    && item.checked() == Some(checked)
            })
        }
    };
    let controls = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(true),
    )
    .await;
    let switch = controls
        .iter()
        .find(|item| item.label() == Some("Learn from answers and overrides"))
        .unwrap()
        .bounds();
    window.simulate_click(switch.center(), Modifiers::default());
    let controls = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(false),
    )
    .await;
    let switch = controls
        .iter()
        .find(|item| item.label() == Some("Learn from answers and overrides"))
        .unwrap()
        .bounds();
    window.simulate_click(switch.center(), Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        wait_for_switch(true),
    )
    .await;
    assert!(host.load_user_profile().await.unwrap().learning_enabled);
    assert!(!root.path().join("project-id").exists());
}

#[gpui::test]
async fn the_missing_model_microphone_is_reachable_and_activated_from_the_keyboard(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    // The composer's controls sit in a fixed Tab order. Walk to each position in a fresh window and
    // press Enter there: with no model, one of the positions is the microphone and opens Voice.
    let mut reached_voice = false;
    for tabs in 1..=10 {
        let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
        let (shell, window) =
            test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
        window
            .condition(&shell, |shell, _| {
                shell.destination_restore_finished && shell.hull_conversation.is_some()
            })
            .await;
        let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
        window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
        for _ in 0..tabs {
            window.simulate_keystrokes("tab");
        }
        window.simulate_keystrokes("enter");
        window.update(|window, cx| window.draw(cx).clear(cx));
        let mut shown = false;
        for _ in 0..20 {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                shown = gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Download voice model"));
            });
            if shown {
                break;
            }
        }
        if shown {
            reached_voice = true;
            break;
        }
    }
    assert!(
        reached_voice,
        "Tab then Enter reaches Settings > Voice from the microphone"
    );
}

#[gpui::test]
async fn reopening_settings_in_one_session_shows_the_page_last_used(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let shortcuts_page = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .any(|item| item.label() == Some("Open keymap file"))
    };
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_settings(window, cx);
            shell
                .settings_view
                .as_ref()
                .unwrap()
                .update(cx, |view, cx| {
                    view.select_page(crate::settings_view::SettingsPage::Shortcuts, cx);
                });
            shell.return_from_settings(window, cx);
            shell.open_settings(window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        shortcuts_page,
    )
    .await;
}

#[gpui::test]
async fn the_missing_model_microphone_opens_settings_on_the_voice_page(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    // A scratch data directory holds no voice model, so the composer's microphone has nothing to record.
    let microphone = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .find(|item| {
                item.label()
                    .is_some_and(|label| label.starts_with("Dictate unavailable"))
            })
            .map(|item| item.bounds().center())
    };
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| microphone(items).is_some(),
    )
    .await;
    let center = window.update(|window, _| {
        microphone(&gpui_kit::base::test_support::snapshots(window)).expect("microphone is drawn")
    });
    window.simulate_click(center, Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Download voice model"))
        },
    )
    .await;
}

#[gpui::test]
async fn arrow_keys_move_between_pages_in_the_wide_settings_sidebar(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_user_model(window, cx)));
    let learned_switch = |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
        items
            .iter()
            .any(|item| item.label() == Some("Learn from answers and overrides"))
    };
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        learned_switch,
    )
    .await;
    // Clicking the Learned entry focuses it; Up must reach the sidebar handler and Enter opens Providers.
    let learned = window.debug_bounds("settings-nav-Learned").unwrap();
    window.simulate_click(learned.center(), Modifiers::default());
    window.simulate_keystrokes("up enter");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| !learned_switch(items),
    )
    .await;
}

#[gpui::test]
async fn global_inbox_opens_without_a_selected_project(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let route = r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#;
    std::fs::write(hull_runtime::host_provider_routes_path(root.path()), route).unwrap();
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.enter_inbox(window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            shell.read(cx).inbox.is_some(),
            "global Inbox must initialize from the host"
        );
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Connect a provider")),
            "Inbox must not show a provider recovery action"
        );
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
    let (root, store, runtime, executor, data) = test_support::decision_runtime_fixture();
    let decision = test_support::create_routed_question(&data, &store)
        .answer
        .decision;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(store);
    drop(executor);
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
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
        .condition(&shell, |shell, _| {
            shell.inbox_count == crate::decisions::InboxCountState::Ready(1)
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
        .condition(&shell, |shell, _| {
            shell.inbox_count == crate::decisions::InboxCountState::Ready(0)
        })
        .await;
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
                    hull_core::CommandId::new(),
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
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Connect")),
    )
    .await;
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
