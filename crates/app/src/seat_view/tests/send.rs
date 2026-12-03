use super::*;

#[gpui::test]
fn retained_attachment_remove_keeps_replacement(test_cx: &mut gpui::TestAppContext) {
    use gpui::InputEvent as _;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let drafts = data.host_data().composer_attachments().clone();
    let first = Arc::new(crate::runtime_data::PendingAttachment {
        display_name: "note.txt".into(),
        contents: crate::runtime_data::AttachmentContent::File(vec![1]),
    });
    let replacement = Arc::new(first.as_ref().clone());
    drafts.set(target.project, target.seat, first.clone(), false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep this draft", window, cx);
            })
        });
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.run_until_parked();
    for replace in [false, true] {
        drafts.set(target.project, target.seat, first.clone(), false);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let position = window
            .debug_bounds("seat-chat.attachment-remove")
            .expect("mounted remove button")
            .center();
        window.update(|window, cx| {
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            if replace {
                view.read(cx)
                    .editor
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                drafts.set(target.project, target.seat, replacement.clone(), false);
                assert!(
                    drafts
                        .get(target.project, target.seat)
                        .is_some_and(|attachment| Arc::ptr_eq(&attachment, &replacement))
                );
            }
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    modifiers: Modifiers::default(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        });
        window.update(|window, cx| {
            assert_eq!(view.read(cx).editor.read(cx).value(), "Keep this draft");
            if replace {
                assert!(
                    view.read(cx)
                        .editor
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                );
            } else {
                window.draw(cx).clear(cx);
                assert!(
                    view.read(cx)
                        .composer
                        .read(cx)
                        .focus
                        .attach_file
                        .is_focused(window)
                );
                assert!(
                    gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .any(|item| {
                            item.label() == Some("Attach file. Files up to 5 MiB.")
                                && item.visible()
                        }),
                    "successful removal should focus visible Attach"
                );
            }
        });
        let current = drafts.get(target.project, target.seat);
        if replace {
            assert!(
                current.is_some_and(|attachment| Arc::ptr_eq(&attachment, &replacement)),
                "retained Remove deleted the replacement"
            );
        } else {
            assert!(
                current.is_none(),
                "fresh Remove did not remove the displayed attachment"
            );
        }
    }
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn send_test_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let runtime = executor.block_on(Runtime::open_local(root)).unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Seat view test project".into(), root.to_owned()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat_id, "Builder".into(), "implementer".into()))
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
            .on_action(
                cx.listener(|this, _: &crate::seat_view::OpenProviderSettings, _, cx| {
                    this.opened = true;
                    cx.notify();
                }),
            )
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
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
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
    window
        .condition(&view, |view, cx| {
            view.model_picker
                .as_ref()
                .is_some_and(|picker| picker.read(cx).label() == "No model selected")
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
        assert!(snapshots.iter().any(|item| item.label()
            == Some("Send message unavailable: Connect a provider to start work.")
            && item.disabled() == Some(true)));
        snapshots
            .iter()
            .find(|item| matches!(item.label(), Some("Connect" | "Connect a provider")))
            .expect("inline provider recovery action")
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
    // Button clicks are synthesized on key-up, so send complete key sequences.
    for (key, message) in [
        ("enter", "Enter opens Settings"),
        ("space", "Space opens Settings"),
    ] {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        window.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(gpui::KeyUpEvent { keystroke });
        assert!(window.update(|_, cx| harness.read(cx).opened), "{message}");
        window.update(|_, cx| harness.update(cx, |harness, _| harness.opened = false));
    }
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
        let identity = view.read(cx).provider_recovery_id.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::RecoveryAction(
                0, identity,
            ))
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
    let (root, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let view = window.update(|_, cx| {
        root.read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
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
        for heading in ["Project commands", "Project skills"] {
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
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    let mut focused = false;
    for _ in 0..7 {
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
    window
        .condition(&view, |view, _| {
            view.command_registry.as_ref().is_some_and(Result::is_ok)
        })
        .await;
    let skill = window.update(|window, cx| {
        window.draw(cx).clear(cx);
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
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned(), None, cx);
            view.apply_send_result(
                Err("temporary send failure".to_owned()),
                failed_run,
                window,
                cx,
            );
            assert_eq!(view.editor.read(cx).value(), "spoken words");

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::runtime_data::SeatMessageResult::Compacted),
                failed_run,
                window,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert!(!view.composer_sending);
            assert!(view.composer_notice.is_none());

            let completed_run = RunId::new();
            view.record_pending_sent_draft(
                target,
                completed_run,
                "spoken words".to_owned(),
                None,
                cx,
            );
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
            view.record_pending_sent_draft(
                target,
                edited_run,
                "submitted text".to_owned(),
                None,
                cx,
            );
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

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("original draft", window, cx);
            });
        });
    });
    window.run_until_parked();
    let restored_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, restored_run, "original draft".into(), None, cx);
            view.focus_composer(window, cx);
        });
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("changed draft");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "changed draft");
    });
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("original draft");
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "original draft");
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, restored_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "original draft");
    });

    let token_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("/review ", window, cx);
                editor
                    .replace_range_with_token(
                        0..8,
                        gpui_component::input::InlineToken::new("review", "/review ")
                            .with_label("/review"),
                        window,
                        cx,
                    )
                    .unwrap();
            });
            view.record_pending_sent_draft(target, token_run, "/review ".into(), None, cx);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("/review ", window, cx);
            });
            view.apply_run_transition(target, token_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        let editor = view.read(cx).editor.read(cx);
        assert_eq!(editor.value(), "/review ");
        assert!(editor.tokens().is_empty());
    });

    let failed_image_run = RunId::new();
    let later_run = RunId::new();
    let image = Arc::new(crate::runtime_data::PendingAttachment {
        display_name: "draft.png".into(),
        contents: crate::runtime_data::AttachmentContent::Image {
            media_type: "image/png".into(),
            bytes: b"image".to_vec(),
        },
    });
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("/review ", window, cx);
                editor
                    .replace_range_with_token(
                        0..8,
                        gpui_component::input::InlineToken::new("review", "/review ")
                            .with_label("/review"),
                        window,
                        cx,
                    )
                    .unwrap();
            });
        });
    });
    window.run_until_parked();
    let recovered_content = window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let content = view.editor.read(cx).content();
            view.record_pending_sent_draft(
                target,
                failed_image_run,
                "/review ".into(),
                Some(image.clone()),
                cx,
            );
            view.record_failed_sent_draft(failed_image_run, "failed".into(), cx);
            view.record_pending_sent_draft(target, later_run, "/review ".into(), None, cx);
            let pending = view.pending_sent_drafts.last().unwrap().clone();
            view.clear_submitted_draft(&pending, cx);
            content
        })
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert!(view.read(cx).editor.read(cx).value().is_empty());
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::Edit(later_run),
            ));
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::SaveDraft("old failure".into()),
            ));
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::Copy(failed_image_run),
            ));
        });
        assert!(view.read(cx).editor.read(cx).value().is_empty());
        assert_eq!(view.read(cx).failed_sent_drafts[0].0.run, failed_image_run);
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::ErrorAction(
                crate::composer_pill::ComposerErrorAction::Edit(failed_image_run),
            ));
        });
    });
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).content(), recovered_content);
        assert!(Arc::ptr_eq(
            &selected_attachment(view.read(cx)).unwrap(),
            &image
        ));
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, later_run, RunState::Completed, cx);
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).content(), recovered_content);
        assert!(Arc::ptr_eq(
            &selected_attachment(view.read(cx)).unwrap(),
            &image
        ));
    });

    let first_run = RunId::new();
    let second_run = RunId::new();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, first_run, "first".into(), None, cx);
            view.record_pending_sent_draft(target, second_run, "second".into(), None, cx);
            view.record_failed_sent_draft(second_run, "failed".into(), cx);
            view.record_failed_sent_draft(first_run, "failed".into(), cx);
            assert_eq!(view.transcript.read(cx).live_failure, Some(first_run));
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn narrow_whitespace_draft_cannot_be_sent_by_pointer_or_enter(test_cx: &mut gpui::TestAppContext) {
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.model_picker = None;
            view.provider_recovery = None;
            view.editor.update(cx, |editor, cx| {
                editor.set_value("  \t ".to_owned(), window, cx)
            });
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(items.iter().any(|item| item.label()
            == Some("Send message unavailable: Write a message")
            && item.disabled() == Some(true)));
    });
    let send = window.debug_bounds("seat-chat.send").unwrap();
    window.simulate_click(send.center(), gpui::Modifiers::default());
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "  \t ");
        assert!(!view.composer_sending && view.message_task.is_none());
        assert!(view.pending_sent_drafts.is_empty());
        assert!(view.failed_sent_drafts.is_empty());
    });
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_run_does_not_block_a_new_message(test_cx: &mut gpui::TestAppContext) {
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
            view.model_picker = None;
            view.provider_recovery = None;
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
            assert!(view.composer_sending);
            assert!(view.message_task.is_some());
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
                    picker.set_target(data.clone(), None, window, cx);
                    picker.set_target(data, Some(seat), window, cx);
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
    provider: Arc<ScriptedProvider>,
}

impl HullChatResponseFixture {
    fn project_seat(
        &self,
        name: &str,
    ) -> (SeatViewTarget, RuntimeProjectData, hull_core::SeatView) {
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        self.executor
            .block_on(self.runtime.create_project(
                project,
                name.into(),
                self.root.path().to_owned(),
            ))
            .unwrap();
        self.executor
            .block_on(self.runtime.create_seat(
                project,
                seat_id,
                "Builder".into(),
                "implementer".into(),
            ))
            .unwrap();
        let seat = self
            .executor
            .block_on(self.runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .remove(0);
        let data = RuntimeProjectData::for_test(
            self.runtime.clone(),
            self.executor.handle().clone(),
            project,
            name,
        );
        (
            SeatViewTarget {
                project: Some(project),
                seat: seat_id,
            },
            data,
            seat,
        )
    }

    fn new() -> Self {
        Self::with_provider_input_tokens(None)
    }

    fn with_provider_input_tokens(input_tokens: Option<u32>) -> Self {
        Self::with_turns(
            input_tokens,
            vec![text_turn("Hull replied"), text_turn("Hull continued")],
        )
    }

    fn with_turns(input_tokens: Option<u32>, turns: Vec<hull_runtime::testing::Turn>) -> Self {
        let root = TempDir::new().unwrap();
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (runtime, data, provider) = Self::host_runtime(&root, &executor, input_tokens, turns);
        Self {
            root,
            runtime,
            executor,
            data,
            provider,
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
            let harness = cx.new(|_| SeatViewFocusHarness { view });
            gpui_kit::base::Root::new(harness, window, cx)
        });
        let view = window.update(|_, cx| {
            harness
                .read(cx)
                .view()
                .clone()
                .downcast::<SeatViewFocusHarness>()
                .unwrap()
                .read(cx)
                .view
                .clone()
        });
        (target, view, window)
    }

    fn host_runtime(
        root: &TempDir,
        executor: &tokio::runtime::Runtime,
        input_tokens: Option<u32>,
        turns: Vec<hull_runtime::testing::Turn>,
    ) -> (
        Runtime,
        crate::runtime_data::RuntimeHostData,
        Arc<ScriptedProvider>,
    ) {
        let route_id = RouteId::from("hull-chat-focus-route");
        let provider_id = ProviderId::from("hull-chat-focus-provider");
        let routes = serde_json::json!({
            "default_route": "hull-chat-focus-route",
            "routes": [{
                "id": "hull-chat-focus-route",
                "provider_id": "hull-chat-focus-provider",
                "provider": "anthropic",
                "endpoint": "https://api.anthropic.com",
                "api_key_env": "PATH",
                "model": "claude-haiku-5-5"
            }]
        });
        std::fs::write(
            root.path().join("provider-routes.json"),
            serde_json::to_vec(&routes).unwrap(),
        )
        .unwrap();
        let provider = ScriptedProvider::new(turns);
        let provider = match input_tokens {
            Some(tokens) => provider.with_input_tokens(tokens),
            None => provider,
        };
        let provider = Arc::new(provider);
        let runtime = executor
            .block_on(Runtime::open_with_providers(
                root.path(),
                vec![Route::new(
                    route_id.clone(),
                    provider_id.clone(),
                    "https://api.anthropic.com",
                    "claude-haiku-5-5",
                    Some(hull_runtime::CredentialRef::from("hull-focus-credential")),
                )],
                vec![ProviderRegistration {
                    id: provider_id,
                    name: "Anthropic".into(),
                    adapter: provider.clone(),
                }],
            ))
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
        (runtime, data, provider)
    }

    fn host_route_settings(route_id: RouteId) -> hull_runtime::HostProviderRouteSettings {
        hull_runtime::HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone()],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                id: route_id,
                enabled: true,
                provider_id: "hull-chat-focus-provider".into(),
                credential_route: None,
                model: "claude-haiku-5-5".into(),
                provider_name: "Anthropic",
                oauth_provider: None,
                supports_effort: true,
                allows_keyless: false,
                has_credential_metadata: true,
            }],
            ..Default::default()
        }
    }

    fn assert_provider_received_attachment(&self, file_path: &std::path::Path, expected: &str) {
        let source_path = file_path.to_string_lossy().into_owned();
        let (received, artifact, path_exposed) = self.provider.requests(|requests| {
            let mut received = false;
            let mut artifact = None;
            let mut path_exposed = false;
            for request in requests {
                for message in &request.messages {
                    for content in message.content() {
                        match content {
                            hull_core::ContentBlock::Text { text } => {
                                received |= text.contains(expected);
                                path_exposed |= text.contains(&source_path);
                            }
                            hull_core::ContentBlock::File {
                                artifact: found,
                                name,
                            } => {
                                if name == file_path.file_name().unwrap().to_str().unwrap() {
                                    artifact = Some(found.clone());
                                }
                                path_exposed |= name.contains(&source_path);
                            }
                            _ => {}
                        }
                    }
                }
            }
            (received, artifact, path_exposed)
        });
        let artifact = artifact.expect("named attachment reaches provider");
        assert_eq!(
            std::fs::read(
                self.root
                    .path()
                    .join("artifacts")
                    .join(artifact.path.as_str())
            )
            .unwrap(),
            std::fs::read(file_path).unwrap()
        );
        assert!(
            received,
            "the complete attachment and user draft reach a provider request only after Send"
        );
        assert!(
            !path_exposed,
            "the source path must not reach provider context"
        );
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
async fn newer_model_choice_suppresses_in_flight_effort_failure(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (_target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| view.route_effort(cx).is_some())
        .await;
    std::fs::write(
        fixture.root.path().join("provider-routes.json"),
        b"invalid synthetic configuration",
    )
    .unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let (route, _) = view.route_effort(cx).unwrap();
            let choice = crate::composer_pill::ModelChoiceTarget::Configured(
                hull_core::SeatModelRoute::new(route.as_str()).unwrap(),
            );
            view.save_effort(route, Some(hull_runtime::ProviderEffort::High), window, cx);
            assert!(view.effort_task.is_some());
            let composer = view.composer.clone();
            view.on_composer_event(
                &composer,
                &crate::composer_pill::ComposerEvent::ModelChanged(choice),
                window,
                cx,
            );
        });
    });
    window
        .condition(&view, |view, _| view.effort_task.is_none())
        .await;
    window.update(|window, cx| {
        assert!(view.read(cx).effort_retry.is_none());
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Couldn’t save reasoning effort."))
        );
    });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn effort_save_failure_stays_until_dismissed_and_retries_only_current_value(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let clock = test_cx.executor();
    let fixture = HullChatResponseFixture::new();
    let (_target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| view.route_effort(cx).is_some())
        .await;
    let path = fixture.root.path().join("provider-routes.json");
    let mut valid_routes: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    valid_routes["routes"][0]
        .as_object_mut()
        .unwrap()
        .remove("api_key_env");
    std::fs::write(&path, b"invalid synthetic configuration").unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("retain draft".to_owned(), window, cx)
            });
            let (route, _) = view.route_effort(cx).unwrap();
            view.save_effort(route, Some(hull_runtime::ProviderEffort::High), window, cx);
        });
    });
    window
        .condition(&view, |view, _| {
            view.effort_retry.is_some() && view.effort_task.is_none()
        })
        .await;
    clock.advance_clock(std::time::Duration::from_secs(12));
    window.run_until_parked();
    let dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save reasoning effort."))
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Retry saving effort"))
        );
        items
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    std::fs::write(&path, serde_json::to_vec(&valid_routes).unwrap()).unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.retry_dismissed_effort(&std::rc::Rc::new(()), window, cx);
            assert!(view.effort_task.is_none(), "stale recovery must not retry");
        });
    });
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(view.read(cx).editor.read(cx).value(), "retain draft");
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Retry saving effort"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    window
        .condition(&view, |view, _| view.effort_task.is_none())
        .await;
    window.update(|_, cx| assert!(view.read(cx).effort_retry.is_none(), "retry save failed"));
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["routes"][0]["effort"], "high");
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "retain draft"));
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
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
    let mut admitted = hull_runtime::testing::run_starts(&fixture.runtime);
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
    let mut admitted = hull_runtime::testing::run_starts(&fixture.runtime);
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
async fn attachment_picker_failure_keeps_retry_inside_composer(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attachment_error_toast("Couldn’t open the file picker.", true, window, cx);
            view.focus_composer(window, cx);
        });
    });
    window.simulate_input("Keep this draft");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .attachment_recovery
                .is_some()
        );
    });
    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let composer = view.read(cx).composer.read(cx);
        assert!(
            composer.focus.attach_file.is_focused(window),
            "first Tab reaches Attach"
        );
    });
    let mut retry_focused = false;
    for _ in 0..12 {
        window.simulate_keystrokes("tab");
        retry_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .attachment_recovery
                .as_ref()
                .is_some_and(|focus| focus.is_focused(window))
        });
        if retry_focused {
            break;
        }
    }
    assert!(retry_focused, "picker Retry is keyboard reachable");
    window.simulate_keystrokes("enter");
    window.simulate_path_prompt_response(|_| None);
    window
        .condition(&view, |view, _| view.attachment_task.is_none())
        .await;
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "Keep this draft"));
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty()
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn attachment_draft_is_target_scoped_across_seat_view_switches(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;

    let file_path = fixture.root.path().join("target-draft.txt");
    std::fs::write(&file_path, "keep this draft").unwrap();
    select_attachment_path(window, Some(file_path));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attachment_error_toast("Couldn’t open the file picker.", true, window, cx);
        });
    });
    let (other_target, project_data, seat) = fixture.project_seat("Attachment draft project");
    let host_data = fixture.data.clone();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                host_data.clone(),
                other_target,
                Some((project_data, seat)),
                window,
                cx,
            )
            .expect("the other project seat is valid");
        });
    });
    window
        .condition(&view, |view, _| {
            view.target == other_target && selected_attachment(view).is_none()
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            !snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t open the file picker."))
        },
    )
    .await;

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(host_data, target, None, window, cx)
                .expect("the Hull target is valid");
        });
    });
    window
        .condition(&view, |view, _| {
            view.target == target
                && selected_attachment(view)
                    .is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if bytes == b"keep this draft"))
        })
        .await;
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty(),
        "switching views must not persist an unsent attachment"
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verifies file selection preservation and explicit-send persistence through the shared Hull composer."
)]
async fn hull_chat_text_file_stays_draft_until_send_and_reaches_the_run(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;

    let file_path = fixture.root.path().join("notes.rs");
    let file_content = "x".repeat(64 * 1024 + 1);
    let file_text = file_content.as_str();
    std::fs::write(&file_path, file_text).unwrap();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Review this file");
    window.update(|window, cx| window.draw(cx).clear(cx));

    window.simulate_keystrokes("tab");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .attach_file
                .is_focused(window),
            "Attach file follows the editor in keyboard focus order"
        );
    });
    window.simulate_keystrokes("enter");
    let selected_path = file_path.clone();
    window.simulate_path_prompt_response(move |options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        Some(vec![selected_path])
    });
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;

    window.update(|_, cx| {
        let view = view.read(cx);
        let attachment = selected_attachment(view).expect("selected file");
        assert_eq!(attachment.display_name, "notes.rs");
        assert!(matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if bytes == file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty(),
        "selection alone must not persist a chat message"
    );
    let saved_draft =
        std::fs::read_to_string(fixture.root.path().join("composer-draft.json")).unwrap();
    assert!(saved_draft.contains("Review this file"));
    assert!(!saved_draft.contains(file_text));
    assert!(!saved_draft.contains(file_path.to_string_lossy().as_ref()));

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attachment_error_toast("Couldn’t open the file picker.", true, window, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry") && snapshot.bounds().origin.y >= gpui::px(0.)
            })
        },
    )
    .await;
    window.update(|window, cx| {
        let focus = view.read(cx).composer.read(cx).focus.send.clone();
        focus.focus(window, cx);
    });
    let mut retry_focused = false;
    for _ in 0..12 {
        window.simulate_keystrokes("tab");
        retry_focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.label() == Some("Retry") && snapshot.focused() == Some(true)
                })
        });
        if retry_focused {
            break;
        }
    }
    assert!(retry_focused, "picker Retry is keyboard reachable");
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    window.simulate_path_prompt_response(|options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        None
    });
    window
        .condition(&view, |view, _| view.attachment_task.is_none())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if bytes == file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty(),
        "picker Retry must reopen the chooser without resending"
    );

    let binary_path = fixture.root.path().join("uncommon.xyz");
    std::fs::write(&binary_path, [0xff, 0xfe]).unwrap();
    select_attachment_path(window, Some(binary_path));
    window.condition(&view, |view, _| {
        view.attachment_task.is_none()
            && selected_attachment(view).as_deref().is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if bytes == &[0xff, 0xfe]))
    }).await;
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "Review this file"));
    select_attachment_path(window, Some(file_path.clone()));
    window.condition(&view, |view, _| {
        view.attachment_task.is_none()
            && selected_attachment(view).as_deref().is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if bytes == file_text.as_bytes()))
    }).await;

    let too_large = fixture.root.path().join("large.weird");
    std::fs::write(&too_large, vec![0xff; 5 * 1024 * 1024 + 1]).unwrap();
    select_attachment_path(window, Some(too_large));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("File exceeds 5 MiB."))
        },
    )
    .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if bytes == file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });

    let unreadable_path = fixture.root.path().join("directory.txt");
    std::fs::create_dir(&unreadable_path).unwrap();
    select_attachment_path(window, Some(unreadable_path));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t read file. Try again."))
        },
    )
    .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if bytes == file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });

    select_attachment_path(window, None);
    window
        .condition(&view, |view, _| view.attachment_task.is_none())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if bytes == file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove_bounds = window
        .debug_bounds("seat-chat.attachment-remove")
        .expect("the attachment chip exposes Remove");
    window.simulate_click(remove_bounds.center(), Modifiers::default());
    window
        .condition(&view, |view, _| selected_attachment(view).is_none())
        .await;
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "Review this file");
    });

    select_attachment_path(window, Some(file_path.clone()));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;

    window.update(|window, cx| window.draw(cx).clear(cx));
    let send_bounds = window
        .debug_bounds("seat-chat.send")
        .expect("a file and text enable Send");
    window.simulate_click(send_bounds.center(), Modifiers::default());
    window
        .condition(&view, |view, cx| {
            !view.composer_sending
                && matches!(view.current_run, Ok(None))
                && view.editor.read(cx).value().is_empty()
                && selected_attachment(view).is_none()
        })
        .await;

    let runs = fixture
        .executor
        .block_on(fixture.data.load_seat_transcript_runs(target))
        .unwrap();
    assert_eq!(runs.len(), 1);
    let page = fixture
        .executor
        .block_on(
            fixture
                .data
                .load_transcript_content_page(target, runs[0].run, None),
        )
        .unwrap();
    let user_messages = page
        .blocks
        .iter()
        .filter(|block| block.message.role() == hull_core::Role::User)
        .flat_map(|block| block.message.content())
        .filter_map(|content| match content {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(user_messages, ["Review this file"]);
    assert!(!user_messages[0].contains(file_path.to_string_lossy().as_ref()));
    fixture.assert_provider_received_attachment(&file_path, user_messages[0]);
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), file_text);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn image_attachment_is_persisted_and_sent_only_after_explicit_send(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    let path = fixture.root.path().join("image.png");
    let bytes = b"\x89PNG\r\n\x1a\nimage";
    std::fs::write(&path, bytes).unwrap();
    select_attachment_path(window, Some(path));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    assert!(fixture.provider.requests(|requests| requests.is_empty()));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("image enables Send");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            !view.composer_sending && selected_attachment(view).is_none()
        })
        .await;
    window
        .condition(&view, |_, _| fixture.provider.request_count() > 0)
        .await;
    let artifact = fixture
        .provider
        .requests(|requests| {
            requests
                .iter()
                .flat_map(|request| &request.messages)
                .flat_map(|message| message.content())
                .find_map(|block| match block {
                    hull_core::ContentBlock::Image { artifact } => Some(artifact.clone()),
                    _ => None,
                })
        })
        .expect("provider received image reference");
    assert_eq!(artifact.media_type.as_deref(), Some("image/png"));
    assert_eq!(
        std::fs::read(
            fixture
                .root
                .path()
                .join("artifacts")
                .join(artifact.path.as_str())
        )
        .unwrap(),
        bytes
    );
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .len(),
        1
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn seat_chat_sends_jpeg_with_original_media_type_and_bytes(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Received the image")]));
    let (runtime, data, target, seat, _) =
        catalog::scripted_model_fixture(root.path(), &executor, provider.clone());
    let (view, window) = catalog::mount_catalog_view(test_cx, data, target, seat);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    let bytes = include_bytes!("seat-chat.jpg");
    let path = root.path().join("attachment.jpg");
    std::fs::write(&path, bytes).unwrap();
    select_attachment_path(window, Some(path));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    assert_eq!(provider.request_count(), 0);
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("JPEG enables Send");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |_, _| provider.request_count() > 0)
        .await;
    let artifact = provider
        .requests(|requests| {
            requests
                .iter()
                .flat_map(|request| &request.messages)
                .filter(|message| message.role() == hull_core::Role::User)
                .flat_map(|message| message.content())
                .find_map(|block| match block {
                    hull_core::ContentBlock::Image { artifact } => Some(artifact.clone()),
                    _ => None,
                })
        })
        .expect("seat provider received a user image reference");
    assert_eq!(artifact.media_type.as_deref(), Some("image/jpeg"));
    assert_eq!(
        std::fs::read(root.path().join("artifacts").join(artifact.path.as_str())).unwrap(),
        bytes.as_slice()
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn binary_file_reaches_provider_with_original_name_and_bytes(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    let path = fixture.root.path().join("attachment.weird");
    let bytes = [0xff, 0x00, 0xfe, 0x01];
    std::fs::write(&path, bytes).unwrap();
    select_attachment_path(window, Some(path));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    assert!(fixture.provider.requests(|requests| requests.is_empty()));
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("file enables Send");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |_, _| fixture.provider.request_count() > 0)
        .await;
    let artifact = fixture
        .provider
        .requests(|requests| {
            requests
                .iter()
                .flat_map(|request| &request.messages)
                .flat_map(|message| message.content())
                .find_map(|block| match block {
                    hull_core::ContentBlock::File { artifact, name }
                        if name == "attachment.weird" =>
                    {
                        Some(artifact.clone())
                    }
                    _ => None,
                })
        })
        .expect("provider received named file");
    assert_eq!(
        std::fs::read(
            fixture
                .root
                .path()
                .join("artifacts")
                .join(artifact.path.as_str())
        )
        .unwrap(),
        bytes
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The mounted journey distinguishes a failed file selection from a rejected send and checks recovery without dispatch."
)]
async fn image_open_failure_and_provider_rejection_preserve_the_composer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_turns(
        Some(65_536),
        vec![vec![Err(
            hull_runtime::ProviderError::UnsupportedCapability,
        )]],
    );
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    let path = fixture.root.path().join("draft.png");
    let image = b"\x89PNG\r\n\x1a\nimage";
    std::fs::write(&path, image).unwrap();
    select_attachment_path(window, Some(path.clone()));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |input, cx| input.set_value("Check this", window, cx))
        })
    });
    let removed_image = fixture.root.path().join("removed.png");
    std::fs::copy(&path, &removed_image).unwrap();
    std::fs::remove_file(&removed_image).unwrap();
    select_attachment_path(window, Some(removed_image));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some("Couldn’t read file. Try again."))
        },
    )
    .await;
    let draft_matches = |view: &SeatView, cx: &gpui::App| {
        view.editor.read(cx).value() == "Check this"
            && selected_attachment(view).as_deref().is_some_and(|file| {
                file.display_name == "draft.png"
                    && matches!(
                        &file.contents,
                        crate::runtime_data::AttachmentContent::Image { media_type, bytes }
                            if media_type == "image/png" && bytes.as_slice() == image
                    )
            })
    };
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(draft_matches(view.read(cx), cx));
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert_eq!(
            snapshots
                .iter()
                .filter(
                    |item| item.visible() && item.label() == Some("Couldn’t read file. Try again.")
                )
                .count(),
            1
        );
        assert!(
            !snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some("Retry"))
        );
    });
    let dismiss = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Dismiss"))
            .expect("attachment read error has a Dismiss action")
            .bounds()
    });
    window.simulate_click(dismiss.center(), Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            !snapshots.iter().any(|item| {
                item.visible() && item.label() == Some("Couldn’t read file. Try again.")
            })
        },
    )
    .await;
    window.update(|_, cx| assert!(draft_matches(view.read(cx), cx)));
    assert_eq!(fixture.provider.request_count(), 0);
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("draft can be sent");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            !view.failed_sent_drafts.is_empty() && !view.composer_sending
        })
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|item| {
                item.visible()
                    && item.label()
                        == Some("The selected model does not support this action. Choose a model that does, then try again.")
            })
        },
    )
    .await;
    let newer_path = fixture.root.path().join("newer.png");
    let newer_image = b"\x89PNG\r\n\x1a\nnewer";
    std::fs::write(&newer_path, newer_image).unwrap();
    select_attachment_path(window, Some(newer_path));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some_and(|file| file.display_name == "newer.png")
                && view.attachment_task.is_none()
        })
        .await;
    let copy = window.update(|window, cx| {
        assert!(view.read(cx).editor.read(cx).value().is_empty());
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Copy message"))
            .expect("an attachment alone changes recovery to Copy message")
            .bounds()
    });
    window.simulate_click(copy.center(), Modifiers::default());
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.editor.read(cx).value().is_empty());
        let file = selected_attachment(view).expect("Copy preserves the selected attachment");
        assert_eq!(file.display_name, "newer.png");
        assert!(matches!(&file.contents, crate::runtime_data::AttachmentContent::Image { bytes, .. } if bytes.as_slice() == newer_image));
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("Check this"));
        window.draw(cx).clear(cx);
    });
    let remove = window
        .debug_bounds("seat-chat.attachment-remove")
        .expect("attachment can be removed");
    window.simulate_click(remove.center(), Modifiers::default());
    window
        .condition(&view, |view, _| selected_attachment(view).is_none())
        .await;
    let edit = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.visible() && item.label() == Some("Edit"))
            .expect("empty composer offers Edit")
            .bounds()
    });
    window.simulate_click(edit.center(), Modifiers::default());
    window
        .condition(&view, |view, cx| draft_matches(view, cx))
        .await;
    assert_eq!(
        fixture.provider.request_count(),
        1,
        "restoring a draft must not resend it"
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn project_seat_clear_shows_an_actionless_success_toast(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (target, project_data, seat) = fixture.project_seat("Clear context project");
    let (_, view, window) = fixture.mount(test_cx);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                fixture.data.clone(),
                target,
                Some((project_data, seat)),
                window,
                cx,
            )
            .unwrap();
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    window.update(|window, cx| {
        view.read(cx)
            .editor
            .clone()
            .update(cx, |editor, cx| editor.set_value("/clear", window, cx));
        window.draw(cx).clear(cx);
    });
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("clear command can be sent");
    window.simulate_click(send.center(), Modifiers::default());
    let message = "Context cleared. Nothing deleted.";
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some(message))
        },
    )
    .await;
    assert_eq!(
        snapshots
            .iter()
            .filter(|item| item.visible() && item.label() == Some(message))
            .count(),
        1
    );
    assert!(
        !snapshots
            .iter()
            .any(|item| item.visible() && item.label() == Some("Retry"))
    );
    window.update(|_, cx| {
        assert!(view.read(cx).editor.read(cx).value().is_empty());
        assert!(view.read(cx).composer_notice.is_none());
    });
    assert_eq!(fixture.provider.request_count(), 0);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn compact_seat_draft_reaches_send_without_sending(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, project_data, seat) = fixture.project_seat("Focus project");
    let host_data = fixture.data.clone();
    let draft_path = fixture.root.path().join("seat-focus-draft.json");
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                host_data,
                target,
                Some((project_data, seat)),
                draft_path,
                window,
                cx,
            )
        });
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(800.)));
    let view = window.update(|_, cx| {
        harness
            .read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Please review the current work.");
    for _ in 0..5 {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| window.draw(cx).clear(cx));
    }
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.composer.read(cx).focus.send.is_focused(window));
        assert_eq!(
            view.editor.read(cx).value(),
            "Please review the current work."
        );
    });
    assert_eq!(fixture.provider.request_count(), 0);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn seat_composer_text_file_reaches_the_project_seat_run(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (target, project_data, seat) = fixture.project_seat("Attachment seat project");
    let host_data = fixture.data.clone();
    let draft_path = fixture.root.path().join("seat-composer-draft.json");
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                host_data,
                target,
                Some((project_data, seat)),
                draft_path,
                window,
                cx,
            )
        });
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let view = window.update(|_, cx| {
        harness
            .read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;

    let file_path = fixture.root.path().join("seat-notes.txt");
    let file_content = "x".repeat(64 * 1024);
    let file_text = file_content.as_str();
    std::fs::write(&file_path, file_text).unwrap();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Review the seat file");
    select_attachment_path(window, Some(file_path.clone()));
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    assert!(
        fixture
            .executor
            .block_on(fixture.data.load_seat_transcript_runs(target))
            .unwrap()
            .is_empty(),
        "the seat composer must keep a selected file in the draft until Send"
    );
    let saved_draft =
        std::fs::read_to_string(fixture.root.path().join("seat-composer-draft.json")).unwrap();
    assert!(!saved_draft.contains(file_text));
    assert!(!saved_draft.contains(file_path.to_string_lossy().as_ref()));

    window.update(|window, cx| window.draw(cx).clear(cx));
    let send_bounds = window
        .debug_bounds("seat-chat.send")
        .expect("the seat composer renders Send");
    window.simulate_click(send_bounds.center(), Modifiers::default());
    window
        .condition(&view, |view, cx| {
            !view.composer_sending
                && matches!(view.current_run, Ok(None))
                && view.editor.read(cx).value().is_empty()
                && selected_attachment(view).is_none()
        })
        .await;

    let runs = fixture
        .executor
        .block_on(fixture.data.load_seat_transcript_runs(target))
        .unwrap();
    assert_eq!(runs.len(), 1);
    fixture.assert_provider_received_attachment(&file_path, "Review the seat file");
    fixture.assert_replies_persisted(target, &["Hull replied"]);
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), file_text);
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

fn selected_attachment(view: &SeatView) -> Option<Arc<crate::runtime_data::PendingAttachment>> {
    view.data
        .composer_attachments()
        .get(view.target.project, view.target.seat)
}

fn select_attachment_path(
    window: &mut gpui::VisualTestContext,
    selection: Option<std::path::PathBuf>,
) {
    window.update(|window, cx| window.draw(cx).clear(cx));
    let attach_bounds = window
        .debug_bounds("seat-chat.attach-file")
        .expect("the Hull composer renders Attach file");
    window.simulate_click(attach_bounds.center(), Modifiers::default());
    window.simulate_path_prompt_response(move |options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        selection.map(|path| vec![path])
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "This verifies the Stop control cancels an in-flight provider stream and clears the active run."
)]
async fn stop_button_cancels_an_externally_started_run_in_an_open_seat(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let directory = TempDir::new().unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat_id = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let provider_started = Arc::new(Notify::new());
    let provider_release = Arc::new(Notify::new());
    let provider_stream_dropped = Arc::new(Notify::new());
    let runtime = tokio_runtime
        .block_on(Runtime::open_with_providers(
            directory.path(),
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
        ))
        .unwrap();

    tokio_runtime
        .block_on(runtime.create_project(
            project,
            "Seat stop test".into(),
            directory.path().to_owned(),
        ))
        .unwrap();
    tokio_runtime
        .block_on(runtime.create_seat(project, seat_id, "Builder".into(), "implementer".into()))
        .unwrap();
    tokio_runtime
        .block_on(runtime.create_task(project, task, "Active work".into(), seat_id))
        .unwrap();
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
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, Some((data, seat)), window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;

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

    window
        .condition(&view, |view, _| view.stream_run == Some(run))
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stop_bounds = window
        .debug_bounds("seat-chat.send")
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
