use super::*;

#[gpui::test]
#[allow(clippy::too_many_lines)] // Keep navigation and delayed authorization in one mounted regression flow.
fn leaving_inbox_for_settings_discards_late_review_link_authorization(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{CommandId, DecisionId, ProjectId, ReviewLink};
    use hull_runtime::{DecisionInboxFilter, Runtime, RuntimeCommand, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);

    let root = tempfile::tempdir().expect("test data directory");
    let project = ProjectId::new();
    let runtime = Runtime::new(
        Store::open(root.path().join("inbox-navigation.sqlite")).expect("test store"),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor");
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Inbox navigation test".into(),
            root: Some(root.path().to_owned()),
        }))
        .expect("test project");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Inbox navigation test",
    );
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        let inbox = cx.new(|cx| {
            crate::decisions_view::DecisionsView::new(
                data,
                DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        shell.update(cx, |shell, _| {
            shell.destination = super::AppDestination::Inbox;
            shell.inbox = Some(inbox);
        });
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let decision = DecisionId::new();
    let link = ReviewLink::Url {
        label: "Review issue".into(),
        target: "https://example.test/after-navigation".into(),
    };
    let request_id = window.update(|_, cx| {
        let inbox = harness
            .read(cx)
            .shell
            .read(cx)
            .inbox
            .clone()
            .expect("mounted inbox");
        inbox.update(cx, |inbox, _| {
            inbox.seed_review_link_activation_for_test(decision, link.clone())
        })
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| shell.open_settings(window, cx));
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    let delayed_result = || {
        Ok(Some(hull_runtime::ReviewLinkActivation::ExternalUrl(
            url::Url::parse("https://example.test/after-navigation").expect("test URL is valid"),
        )))
    };
    window.update(|_, cx| {
        let inbox = harness
            .read(cx)
            .shell
            .read(cx)
            .inbox
            .clone()
            .expect("cached inbox remains alive");
        inbox.update(cx, |inbox, cx| {
            inbox.complete_review_link_activation_for_test(
                request_id,
                decision,
                link.clone(),
                delayed_result(),
                cx,
            );
        });
    });
    assert_eq!(window.opened_url(), None);
}

#[gpui::test]
fn add_project_picker_cancellation_leaves_project_state_unchanged(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, super::AppShell::create_project_from_picker);
    });

    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(!options.multiple);
        None
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_picker_task.is_none());
        assert!(shell.project_command_task.is_none());
        assert!(shell.project_notice.is_none());
    });
}

#[gpui::test]
fn no_project_open_folder_is_initial_keyboard_action_on_home_and_inbox(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoProject)),
                },
            )
        });
        shell.update(cx, |shell, cx| {
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        PaletteActivationHarness { shell }
    });

    for destination in [
        super::AppDestination::ProjectHome,
        super::AppDestination::Inbox,
    ] {
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| shell.set_destination(destination, cx));
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });

        let open_folder_has_focus = window.update(|window, cx| {
            let shell = harness.read(cx).shell.read(cx);
            window.focused(cx) == Some(shell.no_project_open_folder_focus.clone())
        });
        assert!(
            open_folder_has_focus,
            "Open folder should receive initial focus on the no-project state"
        );

        for activation_key in ["enter", "space"] {
            window.simulate_keystrokes(activation_key);
            assert!(
                window.did_prompt_for_paths(),
                "{activation_key} should activate Open folder"
            );
            window.update(|_, cx| {
                let shell = harness.read(cx).shell.read(cx);
                assert!(shell.project_picker_task.is_some());
            });
            window.simulate_path_prompt_response(|options| {
                assert!(!options.files);
                assert!(options.directories);
                assert!(!options.multiple);
                None
            });
            window.run_until_parked();
            window.update(|_, cx| {
                let shell = harness.read(cx).shell.read(cx);
                assert!(shell.project_picker_task.is_none());
                assert_eq!(shell.snapshot.screen, AppScreen::NoProject);
            });
        }
    }

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.set_destination(super::AppDestination::ProjectHome, cx);
        });
        window.draw(cx).clear(cx);
        let changed_focus = shell.read(cx).main_content_focus.clone();
        changed_focus.focus(window, cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(window.focused(cx).as_ref(), Some(&changed_focus));
    });
}

#[gpui::test]
fn routines_navigation_returns_to_shared_no_project_home_without_notice(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoProject)),
                },
            )
        });
        PaletteActivationHarness { shell }
    });

    for origin in [
        super::AppDestination::HullConversation,
        super::AppDestination::Settings,
        super::AppDestination::ProjectHome,
    ] {
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.set_destination(origin, cx);
                shell.open_routines(window, cx);
            });
        });

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert_eq!(shell.snapshot.screen, AppScreen::NoProject);
            assert!(shell.destination == super::AppDestination::ProjectHome);
            assert!(shell.new_work_notice.is_none());
            assert!(shell.routines_view.is_none());
        });
    }
}

#[gpui::test]
fn add_project_picker_selection_handles_the_selected_folder_without_a_runtime(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let selected_root = tempfile::tempdir().expect("selected workspace directory");
    let selected_path = selected_root.path().to_path_buf();
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, super::AppShell::create_project_from_picker);
    });
    assert!(window.did_prompt_for_paths());
    window.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(!options.multiple);
        assert_eq!(options.prompt.as_deref(), Some("Add project"));
        Some(vec![selected_path])
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_picker_task.is_none());
        assert!(shell.project_command_task.is_none());
        assert_eq!(
            shell
                .portable_import_notice
                .as_ref()
                .map(|notice| notice.message.as_str()),
            Some("Hull is not connected")
        );
        assert!(shell.project_notice.is_none());
    });
}

#[gpui::test]
fn selected_project_folder_is_not_silently_discarded_during_another_command(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let selected_root = tempfile::tempdir().expect("selected workspace directory");
    let selected_path = selected_root.path().to_path_buf();
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });

    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.project_command_task =
                Some(cx.spawn(async move |_, _| std::future::pending::<()>().await));
            shell.create_project_from_root(selected_path, cx);
        });
    });
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert_eq!(
            shell
                .portable_import_notice
                .as_ref()
                .map(|notice| notice.message.as_str()),
            Some("A project change is still in progress. Try opening this folder again when it finishes.")
        );
        assert!(shell.project_command_task.is_some());
    });
}

fn write_portable_project_fixture(
    folder: &std::path::Path,
    project: hull_core::ProjectId,
    lead: hull_core::SeatId,
) {
    let manifest_dir = folder.join(".hull");
    let instruction_dir = folder.join("roles");
    std::fs::create_dir_all(&manifest_dir).expect("create portable manifest directory");
    std::fs::create_dir_all(&instruction_dir).expect("create portable instructions directory");
    let manifest = serde_json::json!({
        "version": 1,
        "project": {"id": project.to_string(), "name": "Imported Portable Project"},
        "project_lead_seat_id": lead.to_string(),
        "seats": [{
            "id": lead.to_string(),
            "name": "Builder",
            "role": "implementer",
            "instructions": "roles/builder.md"
        }],
        "pods": [],
        "missions": []
    });
    std::fs::write(
        manifest_dir.join("project.json"),
        serde_json::to_vec(&manifest).expect("serialize portable manifest"),
    )
    .expect("write portable manifest");
    std::fs::write(
        instruction_dir.join("builder.md"),
        "Implement the project carefully and verify the result.",
    )
    .expect("write portable seat instructions");
}

#[gpui::test]
fn opening_portable_folder_selects_and_lists_imported_project(test_cx: &mut gpui::TestAppContext) {
    use crate::shell::runtime_data::RuntimeProjectData;
    use hull_core::{ProjectId, SeatId};
    use hull_runtime::{Runtime, Store};

    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

    let data_root = tempfile::tempdir().expect("test data directory");
    let folder = tempfile::tempdir().expect("portable project folder");
    let project = ProjectId::new();
    let lead = SeatId::new();
    write_portable_project_fixture(folder.path(), project, lead);
    let runtime = Runtime::new(
        Store::open(data_root.path().join("portable-import.sqlite")).expect("test store"),
        data_root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .expect("test runtime");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test executor");
    let data = RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        ProjectId::new(),
        "Before import",
    );
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        });
        shell.update(cx, |shell, _| shell.runtime_data = Some(data));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.create_project_from_root(folder.path().to_path_buf(), cx);
        });
        window.draw(cx).clear(cx);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        window.run_until_parked();
        let finished = window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            shell.project_command_task.is_none()
                && shell.project_list_task.is_none()
                && !shell.project_list_loading
        });
        if finished {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "portable project import did not finish in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.project_command_task.is_none());
        assert_eq!(
            shell.runtime_data.as_ref().map(RuntimeProjectData::project),
            Some(project)
        );
        assert!(shell.project_items.iter().any(|item| item.id == project));
        assert!(matches!(
            shell.destination,
            super::AppDestination::ProjectHome
        ));
        assert_eq!(
            shell
                .portable_import_notice
                .as_ref()
                .map(|notice| notice.message.as_str()),
            Some("Imported Portable Project and its team were imported.")
        );
    });
}

#[test]
fn project_creation_command_preserves_the_selected_folder() {
    let selected_root = tempfile::tempdir().expect("selected workspace directory");
    let selected_path = selected_root.path().to_path_buf();
    let expected_name = selected_path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("temporary directory name");

    let (command, (selected_project, selected_name)) =
        super::project_creation_from_root(selected_path.clone());
    assert_eq!(selected_name, expected_name);
    match command {
        hull_runtime::RuntimeCommand::CreateProject {
            project,
            name,
            root,
            ..
        } => {
            assert_eq!(project, selected_project);
            assert_eq!(name, expected_name);
            assert_eq!(root.as_deref(), Some(selected_path.as_path()));
        }
        _ => panic!("expected project creation command"),
    }
}
