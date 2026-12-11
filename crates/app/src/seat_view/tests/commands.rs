use super::*;
use crate::runtime_data::RuntimeProjectData;

#[gpui::test]
async fn tabbing_through_long_slash_menu_reveals_each_focused_command(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    for index in 0..15 {
        std::fs::write(
            commands.join(format!("command-{index:02}.md")),
            "Test command",
        )
        .unwrap();
    }
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let (view, window) = super::catalog::mount_catalog_view(cx, data, target, seat);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("/");
    window
        .condition(&view, |view, _| view.command_registry.is_some())
        .await;
    let mut seen_later = false;
    for _ in 0..40 {
        window.simulate_keystrokes("tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            for item in gpui_kit::base::test_support::snapshots(window) {
                if item.focused() == Some(true)
                    && item
                        .label()
                        .is_some_and(|label| label.starts_with("/command-"))
                {
                    assert!(
                        item.visible(),
                        "focused command must be visible: {:?}",
                        item.label()
                    );
                    seen_later |= item
                        .label()
                        .is_some_and(|label| label.starts_with("/command-14"));
                }
            }
        });
        if seen_later {
            break;
        }
    }
    assert!(
        seen_later,
        "keyboard traversal reaches commands below the initial viewport"
    );
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "/"));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn escape_from_focused_command_returns_to_the_unchanged_draft(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("review.md"), "Review $1").unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let (view, window) = super::catalog::mount_catalog_view(cx, data, target, seat);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("/");
    window
        .condition(&view, |view, _| view.command_registry.is_some())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let mut headings: Vec<_> = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|item| {
                item.label().is_some_and(|label| {
                    [
                        "Project commands",
                        "User commands",
                        "Project skills",
                        "User skills",
                        "Hull skills",
                        "Built in",
                    ]
                    .contains(&label)
                })
            })
            .map(|item| item.bounds())
            .collect();
        headings.sort_by_key(|bounds| bounds.top());
        assert!(headings.len() >= 2, "multiple command sources are shown");
        assert_eq!(headings[1].top() - headings[0].top(), gpui::px(60.));
    });
    assert!(
        (0..30).any(|_| {
            window.simulate_keystrokes("tab");
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.focused() == Some(true)
                            && item
                                .label()
                                .is_some_and(|label| label.starts_with("/review"))
                    })
            })
        }),
        "the command row must be keyboard reachable"
    );
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/");
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert!(view.command_dismissed.as_deref() == Some("/"));
        assert!(matches!(view.current_run, Ok(None)));
    });
    window.simulate_input("e");
    assert!(
        (0..30).any(|_| {
            window.simulate_keystrokes("tab");
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.focused() == Some(true) && item.label() == Some("Manage skills")
                    })
            })
        }),
        "the menu footer must be keyboard reachable"
    );
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value(), "/e");
        assert!(view.editor.read(cx).focus_handle(cx).is_focused(window));
        assert!(view.command_dismissed.as_deref() == Some("/e"));
        assert!(matches!(view.current_run, Ok(None)));
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

struct ReleaseProvider(Arc<Notify>);

impl Drop for ReleaseProvider {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[gpui::test]
async fn project_command_failure_keeps_draft_then_user_can_send_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let commands = root.path().join(".agents/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("review.md"), "Review $1").unwrap();
    let provider_started = Arc::new(Notify::new());
    let provider_release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("completed")])
            .with_gate(provider_started.clone(), provider_release.clone()),
    );
    let route = RouteId::from("fixture");
    let provider_id = ProviderId::from("fixture");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root.path(),
            vec![Route::new(
                route.clone(),
                provider_id.clone(),
                "https://example.invalid",
                "model",
                None,
            )],
            vec![ProviderRegistration {
                id: provider_id,
                name: "fixture".into(),
                adapter: provider.clone(),
            }],
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(route.clone()),
            configured_routes: vec![route.clone()],
            route_summaries: vec![hull_runtime::ConfiguredRouteSummary {
                enabled: true,
                id: route,
                provider_id: "fixture".into(),
                credential_route: None,
                model: "model".into(),
                provider_name: "fixture",
                oauth_provider: None,
                supports_effort: false,
                allows_keyless: true,
                has_credential_metadata: false,
            }],
            ..Default::default()
        })
        .unwrap();
    let release_guard = ReleaseProvider(provider_release.clone());
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Project".into(), root.path().to_owned()))
        .unwrap();
    executor
        .block_on(runtime.register_host_project_context(root.path(), project))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Builder".into(), "worker".into()))
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .pop()
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Project",
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view
                    .model_picker
                    .as_ref()
                    .is_some_and(|picker| picker.read(cx).selected_route_ready())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("/review 'unclosed");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window.debug_bounds("seat-chat.send").expect("send control");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |view, _| view.composer_error.is_some())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.composer_error.as_deref(),
            Some("Command arguments could not be read. Check the quoting and required arguments.")
        );
        assert_eq!(view.editor.read(cx).value(), "/review 'unclosed");
    });
    assert_eq!(provider.request_count(), 0);
    assert_eq!(
        executor
            .block_on(runtime.project_work_page(project, None, 1))
            .unwrap()
            .total_count,
        0
    );
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.replace_all("/review changes", window, cx);
            });
            view.focus_composer(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let send = window.debug_bounds("seat-chat.send").expect("send control");
    window.simulate_click(send.center(), Modifiers::default());
    let timeout = window.executor().timer(std::time::Duration::from_secs(5));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(provider_started.notified()), Box::pin(timeout))
                .await,
            futures_util::future::Either::Left(((), _))
        ),
        "the user-corrected send reaches the provider"
    );
    assert_eq!(provider.request_count(), 1);
    let messages = provider.requests(|requests| requests[0].messages.clone());
    let texts = messages
        .iter()
        .flat_map(hull_core::Message::content)
        .filter_map(|block| match block {
            hull_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.contains("<hull-command name=\"/review\""))
            .count(),
        1
    );
    assert!(texts.iter().any(|text| text.contains("Review changes")));
    assert!(texts.contains(&"/review changes"));
    assert!(messages.iter().any(|message| {
        message.role() == hull_core::Role::User && message.display_text() == Some("/review changes")
    }));
    drop(release_guard);
    window
        .condition(&view, |view, cx| {
            !view.composer_sending && view.editor.read(cx).value().is_empty()
        })
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[cfg(unix)]
#[gpui::test]
async fn file_mention_tells_same_named_files_apart_and_escape_keeps_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    for path in [
        "docs/release.md",
        ".claude/skills/release/release.md",
        "scripts/release.sh",
        "build/release.md",
        "notes.md",
    ] {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    std::fs::write(root.path().join(".gitignore"), "build/\n").unwrap();
    std::os::unix::fs::symlink(root.path(), root.path().join("parent")).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider);
    let (view, window) = super::catalog::mount_catalog_view(cx, data, target, seat);
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Update from @rele");
    window
        .condition(&view, |view, _| view.project_files.is_some())
        .await;
    assert!(
        window.update(|_, cx| view
            .read(cx)
            .project_files
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .incomplete),
        "following a directory loop leaves the scan incomplete"
    );
    let rows = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let mut rows = gpui_kit::base::test_support::snapshots(window)
                .iter()
                .filter_map(|item| Some((item.bounds().top(), item.label()?.to_owned())))
                .filter(|(_, label)| label.contains("release."))
                .collect::<Vec<_>>();
            rows.sort_by(|left, right| left.0.partial_cmp(&right.0).unwrap());
            rows.into_iter().map(|(_, label)| label).collect::<Vec<_>>()
        })
    };
    assert_eq!(
        rows(window),
        [
            "docs/release.md, selected",
            "scripts/release.sh",
            ".claude/skills/release/release.md",
        ],
        "ignored build/release.md stays out and the shallow file leads"
    );

    window.simulate_keystrokes("escape");
    assert!(rows(window).is_empty());
    window.update(|window, cx| {
        let editor = view.read(cx).editor.read(cx);
        assert_eq!(editor.value(), "Update from @rele");
        assert!(editor.focus_handle(cx).is_focused(window));
    });

    window.simulate_input("a");
    window.simulate_keystrokes("up enter");
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "Update from .claude/skills/release/release.md "
        );
    });
    assert!(rows(window).is_empty());
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
