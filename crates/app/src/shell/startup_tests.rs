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
    wait_for_connect(window).await;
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
        configured_first_run,
    )
    .await;
    std::fs::remove_file(&route_path).unwrap();
    emit_connection_completion(window, &shell);
    wait_for_connect(window).await;
    std::fs::write(&route_path, route).unwrap();
    emit_connection_completion(window, &shell);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        configured_first_run,
    )
    .await;
}

fn configured_first_run(items: &[gpui_kit::base::test_support::ElementSnapshot]) -> bool {
    items
        .iter()
        .any(|item| item.label() == Some("Send message"))
        && !items
            .iter()
            .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        && items.iter().any(|item| item.label() == Some("Not now"))
        && items.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        })
        && items.iter().any(|item| {
            item.label() == Some("01: Provider configured")
                && item.role() == Some(gpui::Role::Label)
        })
        && items.iter().any(|item| {
            item.label() == Some("Send a message to check the connection.")
                && item.role() == Some(gpui::Role::Label)
        })
        && items.iter().any(|item| {
            item.label() == Some("Message Hull") && item.value() == Some("draft stays here")
        })
}

async fn wait_for_connect(window: &mut gpui::VisualTestContext) {
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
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
async fn settings_controls_name_their_provider_and_their_switch(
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
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    // Two providers each have a Connect button; assistive technology must tell them apart.
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            ["Connect OpenAI / ChatGPT", "Connect Anthropic"]
                .iter()
                .all(|name| items.iter().any(|item| item.label() == Some(name)))
        },
    )
    .await;
    window.update(|_, cx| {
        shell
            .read(cx)
            .settings_view
            .clone()
            .unwrap()
            .update(cx, |view, cx| {
                view.select_page(crate::settings_view::SettingsPage::Voice, cx);
            });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Hold to talk"))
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
async fn first_run_not_now_keeps_draft_and_recovery_available(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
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
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    wait_for_connect(window).await;
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Keep this draft");
    let dismiss = assert_first_run_guide(window);
    window.simulate_click(dismiss.center(), Modifiers::default());
    let connect = assert_first_run_dismissed(window);
    window.simulate_click(connect.center(), Modifiers::default());
    window
        .condition(&shell, |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    return_to_hull_chat(window, &shell, &chat).await;
    window.update(|_, cx| {
        assert_eq!(
            shell
                .read(cx)
                .hull_conversation
                .as_ref()
                .unwrap()
                .entity_id(),
            chat.entity_id()
        );
    });
    assert_first_run_dismissed(window);
}

fn assert_first_run_guide(window: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for heading in ["Welcome to Hull", "Getting started"] {
            assert!(
                snapshots.iter().any(|item| item.label() == Some(heading)
                    && item.role() == Some(gpui::Role::Heading))
            );
        }
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Getting started guide")
                    && item.role() == Some(gpui::Role::Group))
        );
        assert_first_run_labels(&snapshots);
        assert_eq!(
            snapshots
                .iter()
                .filter(|item| item.label() == Some("Connect a provider"))
                .count(),
            1
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Dictate"))
        }));
        assert!(
            snapshots.iter().any(|item| item.label()
                == Some("Send message unavailable: Connect a provider to start work.")
                && item.disabled() == Some(true)),
            "Send snapshots: {:?}",
            snapshots
                .iter()
                .filter_map(|item| item
                    .label()
                    .filter(|label| label.starts_with("Send message"))
                    .map(|label| (label.to_owned(), item.disabled())))
                .collect::<Vec<_>>()
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Not now"))
            .unwrap()
            .bounds()
    })
}

fn assert_first_run_labels(items: &[gpui_kit::base::test_support::ElementSnapshot]) {
    for label in [
        "01: Connect a provider",
        "02: Talk to Hull",
        "03: Open a project when you need one",
        "Your AI team, led through one conversation.",
        "A quick guide — you can explore without a project.",
        "Configure a provider to power conversations.",
        "Tell your lead what you need; Hull coordinates the team.",
        "Add a folder when your work needs one.",
    ] {
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some(label) && item.role() == Some(gpui::Role::Label))
        );
    }
}

fn assert_first_run_dismissed(window: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(!snapshots.iter().any(|item| item.label() == Some("Not now")));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Open folder"))
        );
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Message Hull")
                    && item.value() == Some("Keep this draft"))
        );
        snapshots
            .iter()
            .find(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
            .unwrap()
            .bounds()
    })
}

#[gpui::test]
async fn first_run_shows_provider_refresh_as_busy(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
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
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    wait_for_connect(window).await;
    assert_first_run_guide(window);
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        r#"{"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":"http://127.0.0.1:9/v1","model":"fixture"}]}"#,
    ).unwrap();
    window.update(|window, cx| {
        chat.update(cx, |chat, cx| chat.provider_settings_changed(cx));
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Refreshing provider settings")
                    && item.role() == Some(gpui::Role::Button)
                    && item.disabled() == Some(true))
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Connect a provider")
                    && item.role() == Some(gpui::Role::Button))
        );
        assert!(!snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Getting started guide"))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Refreshing provider settings"))
        },
    )
    .await;
}

struct FolderTestPhase(&'static str);

impl Drop for FolderTestPhase {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("first-folder test phase: {}", self.0);
        }
    }
}

#[gpui::test]
async fn first_folder_picker_keeps_hull_chat_open(test_cx: &mut gpui::TestAppContext) {
    let mut phase = FolderTestPhase("startup");
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("first-project");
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
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window
        .condition(&chat, |chat, cx| chat.showing_open_folder(cx))
        .await;
    phase.0 = "provider controls";
    verify_provider_controls(window, &shell, &chat).await;
    phase.0 = "cancel folder picker";
    window.simulate_keystrokes("shift-tab");
    window.simulate_keystrokes("enter");
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|_| None);
    window
        .condition(&shell, |shell, _| shell.project_picker_task.is_none())
        .await;
    assert_composer_focused(window, "focus returns to Hull composer after cancelling");
    phase.0 = "open folder picker";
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
    phase.0 = "project completion";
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
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(!snapshots.iter().any(|item| item.label() == Some("Not now")));
        assert!(snapshots.iter().any(|item| {
            item.label()
                .is_some_and(|label| label.starts_with("Model:"))
        }));
    });
}

async fn verify_provider_controls(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    chat: &gpui::Entity<crate::seat_view::SeatView>,
) {
    let mut phase = FolderTestPhase("provider target");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
        },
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
                    .any(|s| matches!(s.label(), Some("Connect" | "Connect a provider"))),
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
                .find(|s| matches!(s.label(), Some("Connect" | "Connect a provider")))
                .expect("Connect action")
                .bounds()
        });
    phase.0 = "provider pointer activation";
    window.simulate_click(provider_button.center(), Modifiers::default());
    window
        .condition(shell, |shell, _| {
            shell.destination == super::AppDestination::Settings
        })
        .await;
    phase.0 = "provider keyboard activation";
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
    window.simulate_keystrokes("shift-tab shift-tab");
    window.simulate_keystrokes("enter");
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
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
    assert!(
        snapshots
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
async fn pending_bootstrap_shows_starting_until_hull_chat_is_ready(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        assert!(view.read(cx).runtime_bootstrap_task.is_some());
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let starting = snapshots
            .iter()
            .find(|item| item.label() == Some("Starting Hull"))
            .unwrap();
        assert_eq!(starting.role(), Some(gpui::Role::Status));
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Send message"))
        );
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.hull_conversation.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    window.run_until_parked();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Message Hull"))
        );
    });
}

fn gated_startup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let gate = root.path().join("startup-gate");
    assert!(
        std::process::Command::new("/usr/bin/mkfifo")
            .arg(&gate)
            .status()
            .unwrap()
            .success()
    );
    let shell = controlled_shell(
        root.path(),
        "read -r release < \"$HOME/startup-gate\"; exec /bin/sh -c \"$3\"",
    );
    (root, gate, shell)
}

fn open_pending_startup(
    test_cx: &mut gpui::TestAppContext,
    root: &Path,
    shell: &Path,
) -> (gpui::Entity<AppShell>, &'static mut gpui::VisualTestContext) {
    use std::ops::Deref as _;
    let launch = initialized_scratch_launch(test_cx, root, shell);
    let handle = test_cx.update(|cx| {
        use gpui::AppContext as _;
        cx.open_window(gpui::WindowOptions::default(), |window, cx| {
            cx.new(|cx| AppShell::new(window, cx, launch))
        })
        .unwrap()
    });
    let view = handle.root(test_cx).unwrap();
    let window = gpui::VisualTestContext::from_window(*handle.deref(), test_cx).into_mut();
    (view, window)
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
async fn competing_host_startup_error_replaces_pending_view(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Starting Hull"))
        );
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    window.run_until_parked();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Hull couldn't start its agents."))
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Starting Hull"))
        );
    });
}

#[gpui::test]
async fn competing_host_startup_error_releases_settings_retry(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let (_other, other_host) = competing_host();
    let (root, gate, shell) = gated_startup();
    let (view, window) = open_pending_startup(test_cx, root.path(), &shell);
    window.update(|window, cx| {
        view.update(cx, |view, cx| view.open_settings(window, cx));
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Connecting…") && item.disabled() == Some(true))
        );
        cx.set_global(super::RuntimeHostGlobal(std::sync::Arc::new(other_host)));
    });
    let release = std::thread::spawn(move || std::fs::write(gate, b"continue\n"));
    window
        .condition(&view, |view, _| {
            view.runtime_startup_error.is_some() && view.runtime_bootstrap_task.is_none()
        })
        .await;
    release.join().unwrap().unwrap();
    window.run_until_parked();
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots
                .iter()
                .any(|item| item.label() == Some("Connecting…"))
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Reconnect") && item.disabled() != Some(true))
        );
    });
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
        // Focus can be taken back while the first-run guide and composer settle, so wait until the
        // composer really holds it; otherwise Tab starts from the sidebar and Enter hits another control.
        let mut focused = false;
        for _ in 0..200 {
            window.update(|window, cx| {
                chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
                window.draw(cx).clear(cx);
                focused = gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.label() == Some("Message Hull") && item.focused() == Some(true)
                    });
            });
            if focused {
                break;
            }
            window.run_until_parked();
            window
                .executor()
                .timer(std::time::Duration::from_millis(16))
                .await;
        }
        assert!(focused, "the composer takes focus");
        for _ in 0..tabs {
            window.simulate_keystrokes("tab");
        }
        window.simulate_keystrokes("enter");
        // Opening Settings and drawing the page takes a few frames; a slow machine needs real time, not
        // just more frames, so poll with short sleeps for up to two seconds.
        let mut shown = false;
        for _ in 0..100 {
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
            window
                .executor()
                .timer(std::time::Duration::from_millis(20))
                .await;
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
