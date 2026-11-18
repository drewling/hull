use super::*;

fn send_test_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let runtime = Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Seat view test project".into(),
            root.to_owned(),
        ))
        .unwrap();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat_id,
            "Builder".into(),
            "implementer".into(),
        ))
        .unwrap();
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Seat view test project",
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    (runtime, data, target, seat)
}

struct RecoverySettingsHarness {
    view: Entity<SeatView>,
    opened: bool,
}

impl Render for RecoverySettingsHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &crate::keymap::OpenSettings, _, cx| {
                this.opened = true;
                cx.notify();
            }))
            .child(self.view.clone())
    }
}

#[gpui::test]
async fn no_provider_recovery_opens_settings(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = Runtime::new(
        Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let provider_status = runtime.provider_recovery_status(root.path());
    assert!(
        matches!(
            &provider_status,
            hull_runtime::ProviderRecoveryStatus::NoRoute
        ),
        "expected no provider route, got {provider_status:?}"
    );
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        hull_core::ProjectId::new(),
        "scratch",
        root.path().to_owned(),
    )
    .host_data();
    let data_for_assertion = data.clone();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data, target, None, window, cx).unwrap();
        RecoverySettingsHarness {
            view,
            opened: false,
        }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None)) && view.transcript.read(cx).is_empty_hull_chat()
        })
        .await;
    assert_eq!(
        data_for_assertion
            .provider_connection_options()
            .unwrap()
            .len(),
        2
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| {
            let notice = view
                .provider_recovery
                .as_ref()
                .expect("missing provider blocks sends");
            assert!(notice.blocks_send);
            assert_eq!(notice.action_label, "Connect");
            assert_eq!(notice.actions.len(), 1);
            view.focus_composer(window, cx);
        });
    });
    window.simulate_input("Keep this draft");
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.editor.read(cx).value().starts_with("Keep this draft"));
        assert!(!view.composer_sending);
        assert!(matches!(view.current_run, Ok(None)));
    });
    let action = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label() == Some("Connect a provider to start work."))
        );
        snapshots
            .iter()
            .find(|item| item.label() == Some("Connect"))
            .expect("provider recovery action")
            .bounds()
    });
    for _ in 0..6 {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| window.draw(cx).clear(cx));
        if window.update(|window, cx| {
            let composer = view.read(cx).composer.read(cx);
            composer.focus.recovery_actions[0].is_focused(window)
        }) {
            break;
        }
    }
    window.update(|window, cx| {
        let composer = view.read(cx).composer.read(cx);
        assert!(
            composer.focus.recovery_actions[0].is_focused(window),
            "Connect is reachable by Tab"
        );
    });
    window.simulate_keystrokes("enter");
    assert!(
        window.update(|_, cx| harness.read(cx).opened),
        "Enter opens Settings"
    );
    window.update(|_, cx| harness.update(cx, |harness, _| harness.opened = false));
    window.simulate_keystrokes("space");
    assert!(
        window.update(|_, cx| harness.read(cx).opened),
        "Space opens Settings"
    );
    window.update(|_, cx| harness.update(cx, |harness, _| harness.opened = false));
    let provider_status_before = runtime.provider_recovery_status(root.path());
    window.simulate_click(action.center(), gpui::Modifiers::default());
    window.run_until_parked();
    let opened = window.update(|_, cx| {
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .value()
                .starts_with("Keep this draft")
        );
        harness.read(cx).opened
    });
    assert_eq!(
        runtime.provider_recovery_status(root.path()),
        provider_status_before
    );
    assert!(!root.path().join("provider-auth.json").exists());
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    assert!(opened, "provider recovery should open Settings");
}

#[gpui::test]
async fn externally_configured_non_oauth_route_recovery_opens_settings(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::NoRoute
    ));
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        r#"{"default_route":"local","routes":[{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"}]}"#,
    ).unwrap();
    let configured = hull_runtime::load_host_provider_routes(root.path()).unwrap();
    assert_eq!(configured.routes.len(), 1);
    assert!(data.provider_connection_options().unwrap().is_empty());
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::NoRoute
    ));
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        RecoverySettingsHarness {
            view,
            opened: false,
        }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::RecoveryAction(0))
        });
    });
    window.run_until_parked();
    let opened = window.update(|_, cx| harness.read(cx).opened);
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    assert!(
        opened,
        "the recovery action should open Settings for the empty-profile state"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises real project discovery and selection through the mounted composer."
)]
async fn choosing_a_discovered_command_inserts_it_without_starting_a_run(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    let skills = root.path().join(".agents/skills/review");
    let inspect_skill = root.path().join(".agents/skills/inspect");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::create_dir_all(&inspect_skill).unwrap();
    std::fs::write(
        commands.join("review.md"),
        "---\ndescription: Review project changes\n---\nReview the work",
    )
    .unwrap();
    std::fs::write(
        skills.join("SKILL.md"),
        "---\nname: review\ndescription: Lower priority skill\n---\nReview skill",
    )
    .unwrap();
    std::fs::write(
        inspect_skill.join("SKILL.md"),
        "---\nname: inspect\ndescription: Inspect project\n---\nInspect the work",
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("/");
    window
        .condition(&view, |view, _| view.command_registry.is_some())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        for heading in ["Project command", "Project skill"] {
            assert!(
                snapshots
                    .iter()
                    .any(|item| item.role() == Some(gpui::Role::Heading)
                        && item.label() == Some(heading)),
                "visible results are grouped by their actual source"
            );
        }
        assert!(
            snapshots.iter().any(|snapshot| snapshot
                .label()
                .is_some_and(|label| label.contains("/inspect")
                    && label.contains("Project skill")
                    && label.contains("Inspect project"))),
            "project skill with source and description is visible"
        );
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.replace_all("/rev", window, cx));
        });
        window.draw(cx).clear(cx);
    });
    let bounds = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot.label().is_some_and(|label| {
                    label.contains("/review")
                        && label.contains("Project command")
                        && label.contains("Review project changes")
                })
            })
            .expect("project command wins over the skill and exposes its source and description")
            .bounds()
    });
    window.simulate_click(bounds.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "/review "));
    window.simulate_input("file");
    window.update(|window, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "/review file");
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.replace_all("/rev", window, cx));
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let mut focused = false;
    for _ in 0..6 {
        window.simulate_keystrokes("shift-tab");
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|snapshot| {
                    snapshot.label().is_some_and(|label| {
                        label.contains("/review") && label.contains("Project command")
                    })
                })
                .expect("filtered command remains visible")
                .focused()
                == Some(true)
        });
        if focused {
            break;
        }
    }
    assert!(focused, "keyboard traversal reaches the command");
    let enter = gpui::Keystroke::parse("enter").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    window.run_until_parked();
    window.update(|window, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "/review ");
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.replace_all("/ins", window, cx));
        });
        window.draw(cx).clear(cx);
    });
    let skill = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label.contains("/inspect") && label.contains("Project skill")
                })
            })
            .expect("filtered project skill is available")
            .bounds()
    });
    window.simulate_click(skill.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "/inspect "));
    assert!(
        executor
            .block_on(runtime.seat_transcript_runs(target.project, target.seat))
            .unwrap()
            .is_empty()
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises discovery and selection on the mounted project-free composer."
)]
async fn hull_chat_discovers_user_commands_without_sending_on_selection(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    let skill = root.path().join(".agents/skills/review");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        commands.join("review.md"),
        "---\ndescription: User review\n---\nReview the work",
    )
    .unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Lower priority skill\n---\nReview skill",
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("/rev");
    window
        .condition(&view, |view, _| view.command_registry.is_some())
        .await;
    let bounds = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot.label().is_some_and(|label| {
                    label.contains("/review")
                        && label.contains("User command")
                        && label.contains("User review")
                })
            })
            .expect("user command wins over same-name skill")
            .bounds()
    });
    window.simulate_click(bounds.center(), Modifiers::default());
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "/review "));
    assert!(
        data.load_seat_transcript_runs(target)
            .await
            .unwrap()
            .is_empty()
    );
    drop(view);
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn hull_chat_context_ring_appears_only_when_usage_gives_a_percentage(
    test_cx: &mut gpui::TestAppContext,
) {
    fn ring_present(window: &mut Window, cx: &mut gpui::App) -> bool {
        // The view hands status to the composer while rendering, so the composer shows it a frame later.
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.starts_with("Latest response"))
            })
    }
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;

    window.update(|window, cx| assert!(!ring_present(window, cx)));
    // Chat Completions style usage without cache counts has no computable percentage.
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.context_usage =
                hull_runtime::ContextUsageState::Reported(hull_runtime::ContextUsageSnapshot {
                    tokens: hull_core::TokenUsage {
                        input: 80,
                        ..hull_core::TokenUsage::default()
                    },
                    context_window_tokens: Some(200),
                });
            cx.notify();
        });
    });
    window.update(|window, cx| assert!(!ring_present(window, cx)));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.context_usage =
                hull_runtime::ContextUsageState::Reported(hull_runtime::ContextUsageSnapshot {
                    tokens: hull_core::TokenUsage {
                        input: 80,
                        cache_read: Some(5),
                        cache_write: Some(15),
                        ..hull_core::TokenUsage::default()
                    },
                    context_window_tokens: Some(200),
                });
            cx.notify();
        });
    });
    window.update(|window, cx| assert!(ring_present(window, cx)));

    drop(view);
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
fn focusing_a_seat_opens_keyboard_focus_in_the_composer(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().expect("test data directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test executor starts");
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "the composer editor owns focus after opening a seat"
        );
    });

    drop(view);
    drop(runtime);
    drop(executor);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "This verifies cleanup and preservation across sequential send outcomes and newer composer work."
)]
fn seat_send_clears_only_after_completed_run_and_preserves_newer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let failed_run = RunId::new();

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("spoken words", window, editor_cx);
            });
            view.composer_sending = true;
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned());
            view.apply_send_result(Err("temporary send failure".to_owned()), failed_run, cx);
            assert_eq!(view.editor.read(cx).value(), "spoken words");

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::runtime_data::SeatMessageResult::Compacted),
                failed_run,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert!(!view.composer_sending);
            assert!(view.composer_notice.is_none());

            let completed_run = RunId::new();
            view.record_pending_sent_draft(target, completed_run, "spoken words".to_owned());
            view.apply_run_transition(target, completed_run, RunState::Failed, cx);
            assert_eq!(view.editor.read(cx).value(), "spoken words");
            view.apply_run_transition(target, completed_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "");
        });
    });

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("submitted text", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    let edited_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, edited_run, "submitted text".to_owned());
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("newer draft", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, edited_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "newer draft");
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_run_blocks_send_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.current_run = Err(ViewError::Unknown);
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn seat_send_waits_for_initial_model_selection(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat.clone())),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let project = view.project_seat.as_ref().unwrap().0.project();
            let data = crate::runtime_data::RuntimeModelData::new(view.data.clone(), Some(project));
            let seat = view.target.seat;
            view.model_picker
                .as_ref()
                .unwrap()
                .update(cx, |picker, cx| {
                    picker.set_target(data.clone(), None, cx);
                    picker.set_target(data, Some(seat), cx);
                });
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });

            assert_eq!(
                view.model_picker
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .first_load_blocker(),
                Some("Waiting for the model to load.")
            );
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert_eq!(
                view.composer_error.as_deref(),
                Some("Waiting for the model to load.")
            );
            assert!(!view.composer_sending);
            assert!(view.message_task.is_none());
        });

        window.draw(cx).clear(cx);
        let send_disabled = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot.role() == Some(gpui::Role::Button)
                    && snapshot
                        .label()
                        .is_some_and(|label| label.starts_with("Send message unavailable:"))
            })
            .map(|snapshot| snapshot.disabled());
        assert_eq!(send_disabled, Some(Some(true)));
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

struct HullChatResponseFixture {
    root: TempDir,
    runtime: Runtime,
    executor: tokio::runtime::Runtime,
    data: crate::runtime_data::RuntimeHostData,
}

impl HullChatResponseFixture {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (runtime, data) = Self::host_runtime(&root, &executor);
        Self {
            root,
            runtime,
            executor,
            data,
        }
    }

    fn mount<'a>(
        &self,
        test_cx: &'a mut gpui::TestAppContext,
    ) -> (
        SeatViewTarget,
        Entity<SeatView>,
        &'a mut gpui::VisualTestContext,
    ) {
        let target = SeatViewTarget {
            project: None,
            seat: self.data.hull_seat_id(),
        };
        let data = self.data.clone();
        let draft_path = self.root.path().join("composer-draft.json");
        let (harness, window) = test_cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| {
                SeatView::new_with_draft_preferences_path(
                    data, target, None, draft_path, window, cx,
                )
            });
            SeatViewFocusHarness { view }
        });
        let view = window.update(|_, cx| harness.read(cx).view.clone());
        (target, view, window)
    }

    fn host_runtime(
        root: &TempDir,
        executor: &tokio::runtime::Runtime,
    ) -> (Runtime, crate::runtime_data::RuntimeHostData) {
        let route_id = RouteId::from("hull-chat-focus-route");
        let provider_id = ProviderId::from("hull-chat-focus-provider");
        let routes = serde_json::json!({
            "default_route": "hull-chat-focus-route",
            "routes": [{
                "id": "hull-chat-focus-route",
                "provider_id": "hull-chat-focus-provider",
                "provider": "chat_completions",
                "endpoint": "https://example.invalid/v1",
                "api_key_env": "PATH",
                "model": "fixture-model"
            }]
        });
        std::fs::write(
            root.path().join("provider-routes.json"),
            serde_json::to_vec(&routes).unwrap(),
        )
        .unwrap();
        let provider = Arc::new(ScriptedProvider::new(vec![
            text_turn("Hull replied"),
            text_turn("Hull continued"),
        ]));
        let runtime = Runtime::new(
            Store::open(root.path().join("hull.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![Route::new(
                route_id.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "fixture-model",
                Some(hull_runtime::CredentialRef::from("hull-focus-credential")),
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "Hull focus fixture".into(),
                adapter: provider,
            }],
        )
        .unwrap();
        runtime
            .set_initial_host_provider_route_settings(Self::host_route_settings(route_id))
            .unwrap();
        let data = RuntimeProjectData::for_test_with_data_dir(
            runtime.clone(),
            executor.handle().clone(),
            hull_core::ProjectId::new(),
            "Hull focus fixture",
            root.path().to_path_buf(),
        )
        .host_data();
        (runtime, data)
    }

    fn host_route_settings(route_id: RouteId) -> hull_runtime::HostProviderRouteSettings {
        hull_runtime::HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: route_id,
                provider_id: "hull-chat-focus-provider".into(),
                credential_route: None,
                model: "fixture-model".into(),
                provider_name: "OpenAI",
                oauth_provider: None,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..Default::default()
        }
    }

    fn assert_replies_persisted(&self, target: SeatViewTarget, expected_replies: &[&str]) {
        let runs = self
            .executor
            .block_on(self.data.load_seat_transcript_runs(target))
            .unwrap();
        assert_eq!(runs.len(), expected_replies.len());
        let mut replies = Vec::new();
        for run in runs {
            let page = self
                .executor
                .block_on(
                    self.data
                        .load_transcript_content_page(target, run.run, None),
                )
                .unwrap();
            for block in page.blocks {
                if block.message.role() == hull_core::Role::Assistant {
                    replies.extend(block.message.content().iter().filter_map(
                        |content| match content {
                            hull_core::ContentBlock::Text { text } => Some(text.to_owned()),
                            _ => None,
                        },
                    ));
                }
            }
        }
        assert_eq!(replies.len(), expected_replies.len());
        for expected in expected_replies {
            assert!(
                replies.iter().any(|reply| reply.as_str() == *expected),
                "missing Hull reply: {expected}"
            );
        }
    }
}

fn seat_stop_test_route() -> Route {
    Route::new(
        RouteId::from("seat-stop-test-route"),
        ProviderId::from("seat-stop-test-provider"),
        "https://example.invalid",
        "fixture-model",
        None,
    )
}

#[gpui::test]
async fn hull_chat_enter_on_empty_draft_does_not_insert_newline_or_send(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, Ok(None)) && !view.composer_sending
        })
        .await;
    let mut admitted = fixture.runtime.subscribe_run_admitted();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "");
        assert!(!view.composer_sending);
    });
    assert!(admitted.try_recv().is_err());
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn hull_chat_enter_sends_the_draft_and_continues(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, Ok(None)) && !view.composer_sending
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Hello Hull");
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            !view.composer_sending
                && matches!(view.current_run, Ok(None))
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    fixture.assert_replies_persisted(target, &["Hull replied"]);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn hull_chat_shift_enter_keeps_a_draft_until_send_is_clicked(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, Ok(None)) && !view.composer_sending
        })
        .await;
    let mut admitted = fixture.runtime.subscribe_run_admitted();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Hello");
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(view.editor.read(cx).value(), "Hello");
    });
    window.simulate_keystrokes("shift-enter");
    let (sending, active_run) = window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.editor.read(cx).value(),
            "Hello\n",
            "Shift-Enter must add a newline"
        );
        (view.composer_sending, !matches!(view.current_run, Ok(None)))
    });
    let admission_observed = admitted.try_recv().is_ok();
    assert!(
        !sending && !active_run && !admission_observed,
        "Shift-Enter must not send: sending={sending}, active_run={active_run}, admission_observed={admission_observed}"
    );
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty(),
        "Shift-Enter must not start a run"
    );
    window.simulate_input("again");
    window.simulate_keystrokes("secondary-enter");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(
            matches!(view.current_run, Ok(None)) && !view.composer_sending,
            "secondary Enter must retain its existing no-send behavior"
        );
        assert!(view.editor.read(cx).value().starts_with("Hello\nagain"));
    });
    assert!(admitted.try_recv().is_err());
    send_hull_message(window, &view, "").await;
    fixture.assert_replies_persisted(target, &["Hull replied"]);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn hull_chat_continues_without_a_project_after_scripted_replies(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;

    send_hull_message(window, &view, "Hello Hull").await;
    send_hull_message(window, &view, "Continue without a project").await;
    fixture.assert_replies_persisted(target, &["Hull replied", "Hull continued"]);

    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "the composer retains focus after Hull replies"
        );
    });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

async fn send_hull_message(
    window: &mut gpui::VisualTestContext,
    view: &Entity<SeatView>,
    text: &str,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input(text);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send_bounds = window
        .debug_bounds("seat-chat.send")
        .expect("the Hull composer renders its Send control");
    window.simulate_click(send_bounds.center(), Modifiers::default());
    window
        .condition(view, |view, cx| {
            !view.composer_sending
                && matches!(view.current_run, Ok(None))
                && view.editor.read(cx).value().is_empty()
        })
        .await;
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "This verifies the Stop control cancels an in-flight provider stream and clears the active run."
)]
async fn stop_button_cancels_an_active_seat_run(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let artifact_root = directory.path().join("artifacts");
    let database = directory.path().join("hull.sqlite3");
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let provider_started = Arc::new(Notify::new());
    let provider_release = Arc::new(Notify::new());
    let provider_stream_dropped = Arc::new(Notify::new());
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store,
        &artifact_root,
        vec![seat_stop_test_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("seat-stop-test-provider"),
            name: "seat-stop-fixture".into(),
            adapter: Arc::new(
                ScriptedProvider::new(vec![text_turn("In-flight reply")])
                    .with_gate(provider_started.clone(), provider_release)
                    .with_gate_drop_observation(provider_stream_dropped.clone()),
            ),
        }],
    )
    .unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    tokio_runtime
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Seat stop test".into(),
            directory.path().to_owned(),
        ))
        .unwrap();
    tokio_runtime
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat_id,
            "Builder".into(),
            "implementer".into(),
        ))
        .unwrap();
    tokio_runtime
        .block_on(runtime.create_task(
            CommandId::new(),
            project,
            task,
            "Active work".into(),
            seat_id,
        ))
        .unwrap();
    let run = RunId::new();
    let initial_generate = {
        let runtime = runtime.clone();
        tokio_runtime.spawn(async move {
            runtime
                .generate(
                    seat_id,
                    hull_runtime::SeatMessageExecution {
                        run,
                        work: Some((Scope::new(project, None, None).unwrap(), task)),
                        route: RouteId::from("seat-stop-test-route"),
                        max_output_tokens: Some(8),
                    },
                    Vec::new(),
                    None,
                )
                .await
        })
    };
    tokio_runtime
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                provider_started.notified(),
            )
            .await
        })
        .expect("fake provider entered its active stream within 10 seconds");

    let seat = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        tokio_runtime.handle().clone(),
        project,
        "Seat stop test",
    );
    let (_harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stop_bounds = window
        .debug_bounds("seat-view-stop-run")
        .expect("an active seat run exposes its Stop control");
    window.simulate_click(stop_bounds.center(), Modifiers::default());
    let stopped_generation = tokio_runtime
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), initial_generate).await
        })
        .expect("stopping the seat cancels its pending provider stream")
        .unwrap();
    assert!(stopped_generation.is_err());
    tokio_runtime
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                provider_stream_dropped.notified(),
            )
            .await
        })
        .expect("Stop drops the exact provider stream held at its gate");
    let stopped = tokio_runtime
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap();
    assert!(matches!(&stopped.seats[0].current_run, Ok(None)));
    tokio_runtime
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
