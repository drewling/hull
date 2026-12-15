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
        contents: crate::runtime_data::AttachmentContent::File(vec![1].into()),
    });
    let replacement = Arc::new(first.as_ref().clone());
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
        drafts.add(target.project, target.seat, [first.clone()], false);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let position = window
            .debug_bounds("seat-chat.attachment-remove-0")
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
                drafts.remove(target.project, target.seat, std::slice::from_ref(&first));
                drafts.add(target.project, target.seat, [replacement.clone()], false);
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
                matches!(current.as_slice(), [only] if Arc::ptr_eq(only, &replacement)),
                "retained Remove deleted the replacement"
            );
        } else {
            assert!(
                current.is_empty(),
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
        .pop()
        .unwrap();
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
            view.record_pending_sent_draft(
                target,
                failed_run,
                "spoken words".to_owned(),
                Vec::new(),
                cx,
            );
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
                Vec::new(),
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
                Vec::new(),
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
            view.record_pending_sent_draft(
                target,
                restored_run,
                "original draft".into(),
                Vec::new(),
                cx,
            );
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
            view.record_pending_sent_draft(target, token_run, "/review ".into(), Vec::new(), cx);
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
            bytes: b"image".as_slice().into(),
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
                vec![image.clone()],
                cx,
            );
            view.record_failed_sent_draft(failed_image_run, "failed".into(), cx);
            view.record_pending_sent_draft(target, later_run, "/review ".into(), Vec::new(), cx);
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
            view.record_pending_sent_draft(target, first_run, "first".into(), Vec::new(), cx);
            view.record_pending_sent_draft(target, second_run, "second".into(), Vec::new(), cx);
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
            .pop()
            .unwrap();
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
                    data, target, None, draft_path, None, window, cx,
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
                .block_on(self.data.load_transcript_page(target, run.run, None))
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
            view.save_effort(route, Some("high".to_owned()), window, cx);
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
async fn effort_save_failure_toast_stays_until_retried(test_cx: &mut gpui::TestAppContext) {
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
            view.save_effort(route, Some("high".to_owned()), window, cx);
        });
    });
    window
        .condition(&view, |view, _| {
            view.effort_retry.is_some() && view.effort_task.is_none()
        })
        .await;
    clock.advance_clock(std::time::Duration::from_secs(12));
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Couldn’t save reasoning effort.")),
            "the failure stays up with its retry until it is used or dismissed"
        );
        assert_eq!(view.read(cx).editor.read(cx).value(), "retain draft");
        items
            .iter()
            .find(|item| item.label() == Some("Retry saving effort"))
            .unwrap()
            .bounds()
            .center()
    });
    std::fs::write(&path, serde_json::to_vec(&valid_routes).unwrap()).unwrap();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.retry_effort_save(&std::rc::Rc::new(()), window, cx);
            assert!(view.effort_task.is_none(), "stale recovery must not retry");
        });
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
                    .is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if **bytes == *b"keep this draft"))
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
async fn edit_menu_commands_are_available_only_when_the_composer_can_perform_them(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui_component::input::{Copy, Cut, Redo, SelectAll, Undo};

    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    // The native Edit menu validates each item with `is_action_available` on the drawn frame.
    let available = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            [
                window.is_action_available(&Cut, cx),
                window.is_action_available(&Copy, cx),
                window.is_action_available(&Undo, cx),
                window.is_action_available(&Redo, cx),
            ]
        })
    };

    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    assert_eq!(
        available(window),
        [false, false, false, false],
        "empty composer"
    );

    window.simulate_input("draft");
    assert_eq!(
        available(window),
        [false, false, true, false],
        "typed, nothing selected"
    );

    window.dispatch_action(SelectAll);
    assert_eq!(
        available(window),
        [true, true, true, false],
        "text selected"
    );

    window.dispatch_action(Cut);
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value().as_ref(), ""));
    assert_eq!(available(window), [false, false, true, false], "after Cut");

    window.dispatch_action(Undo);
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value().as_ref(), "draft"));
    assert!(available(window)[3], "Redo is available after Undo");

    window.dispatch_action(Redo);
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value().as_ref(), ""));
    assert!(!available(window)[3], "Redo is spent");

    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn pasting_an_image_attaches_it_and_pasting_text_does_not(
    test_cx: &mut gpui::TestAppContext,
) {
    use gpui::{ClipboardEntry, ClipboardItem, Image, ImageFormat};

    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::with_provider_input_tokens(Some(65_536));
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));

    let png = b"\x89PNG\r\n\x1a\nscreenshot".to_vec();
    window.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                png.clone(),
            ))],
        });
    });
    window.dispatch_action(gpui_component::input::Paste);
    window
        .condition(&view, |view, _| {
            selected_attachment(view).is_some() && view.attachment_task.is_none()
        })
        .await;
    window.update(|_, cx| {
        let attachment = selected_attachment(view.read(cx)).unwrap();
        assert_eq!(attachment.display_name, "Pasted image.png");
        assert!(matches!(
            &attachment.contents,
            crate::runtime_data::AttachmentContent::Image { media_type, bytes }
                if media_type == "image/png" && **bytes == *png
        ));
    });

    window.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("plain words".into())));
    window.dispatch_action(gpui_component::input::Paste);
    window.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.editor.read(cx).value().as_ref(), "plain words");
        assert_eq!(
            view.data
                .composer_attachments()
                .get(view.target.project, view.target.seat)
                .len(),
            1
        );
    });
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follows several files from the picker through removal, a seat switch and one send."
)]
async fn several_files_stay_with_their_chat_and_send_together(test_cx: &mut gpui::TestAppContext) {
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
    let path = |name: &str| {
        let path = fixture.root.path().join(name);
        std::fs::write(&path, name).unwrap();
        path
    };
    let names = |view: &SeatView| {
        view.data
            .composer_attachments()
            .get(view.target.project, view.target.seat)
            .iter()
            .map(|file| file.display_name.clone())
            .collect::<Vec<_>>()
    };
    let (first, second, third) = (path("before.png.txt"), path("after.txt"), path("build.log"));

    // One picker selection adds both files; a later one adds to them.
    window.update(|window, cx| window.draw(cx).clear(cx));
    let attach = window
        .debug_bounds("seat-chat.attach-file")
        .unwrap()
        .center();
    window.simulate_click(attach, Modifiers::default());
    window.simulate_path_prompt_response(move |options| {
        assert!(options.multiple);
        Some(vec![first, second])
    });
    window
        .condition(&view, |view, _| {
            names(view).len() == 2 && view.attachment_task.is_none()
        })
        .await;
    select_attachment_path(window, Some(third));
    window
        .condition(&view, |view, _| {
            names(view).len() == 3 && view.attachment_task.is_none()
        })
        .await;

    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove_second = window
        .debug_bounds("seat-chat.attachment-remove-1")
        .expect("each file has its own Remove");
    window.simulate_click(remove_second.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            names(view) == ["before.png.txt", "build.log"]
        })
        .await;

    let (other_target, project_data, seat) = fixture.project_seat("Several files project");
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
            view.target == other_target && names(view).is_empty()
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(host_data, target, None, window, cx)
                .expect("the Hull target is valid");
        });
    });
    window
        .condition(&view, |view, cx| {
            view.target == target
                && names(view) == ["before.png.txt", "build.log"]
                && !view.transcript.read(cx).is_hull_history_unresolved()
                && view.model_picker.as_ref().is_some_and(|picker| {
                    picker.read(cx).first_load_blocker().is_none()
                        && picker.read(cx).submission_blocker().is_none()
                })
        })
        .await;

    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("files alone enable Send");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            !view.composer_sending && matches!(view.current_run, Ok(None)) && names(view).is_empty()
        })
        .await;
    let runs = fixture
        .executor
        .block_on(fixture.data.load_seat_transcript_runs(target))
        .unwrap();
    assert_eq!(runs.len(), 1);
    let page = fixture
        .executor
        .block_on(fixture.data.load_transcript_page(target, runs[0].run, None))
        .unwrap();
    let sent = page
        .blocks
        .iter()
        .filter(|block| block.message.role() == hull_core::Role::User)
        .flat_map(|block| block.message.content())
        .filter_map(|content| match content {
            hull_core::ContentBlock::File { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        sent,
        ["before.png.txt", "build.log"],
        "one message carries the kept files in order"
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
        assert!(options.multiple);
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
        assert!(matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if **bytes == *file_text.as_bytes()));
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

    let binary_path = fixture.root.path().join("uncommon.xyz");
    std::fs::write(&binary_path, [0xff, 0xfe]).unwrap();
    select_attachment_path(window, Some(binary_path));
    window.condition(&view, |view, _| {
        view.attachment_task.is_none()
            && selected_attachment(view).as_deref().is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if **bytes == [0xff, 0xfe]))
    }).await;
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "Review this file"));
    // A second selection adds to the draft; removing it leaves the first file.
    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove_binary = window
        .debug_bounds("seat-chat.attachment-remove-1")
        .unwrap();
    window.simulate_click(remove_binary.center(), Modifiers::default());
    window.condition(&view, |view, _| {
        selected_attachment(view).as_deref().is_some_and(|attachment| matches!(&attachment.contents, crate::runtime_data::AttachmentContent::File(bytes) if **bytes == *file_text.as_bytes()))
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
                .any(|snapshot| snapshot.label() == Some("large.weird: over 5 MiB"))
        },
    )
    .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if **bytes == *file_text.as_bytes()));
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
                .any(|snapshot| snapshot.label() == Some("directory.txt: unreadable"))
        },
    )
    .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if **bytes == *file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });

    select_attachment_path(window, None);
    window
        .condition(&view, |view, _| view.attachment_task.is_none())
        .await;
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(matches!(selected_attachment(view).as_deref().map(|file| &file.contents), Some(crate::runtime_data::AttachmentContent::File(bytes)) if **bytes == *file_text.as_bytes()));
        assert_eq!(view.editor.read(cx).value(), "Review this file");
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    let remove_bounds = window
        .debug_bounds("seat-chat.attachment-remove-0")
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
        .block_on(fixture.data.load_transcript_page(target, runs[0].run, None))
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
                .any(|item| item.label() == Some("removed.png: unreadable"))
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
                            if media_type == "image/png" && **bytes == *image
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
                .filter(|item| item.visible() && item.label() == Some("removed.png: unreadable"))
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
            !snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some("removed.png: unreadable"))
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
        assert!(matches!(&file.contents, crate::runtime_data::AttachmentContent::Image { bytes, .. } if **bytes == *newer_image));
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("Check this"));
        window.draw(cx).clear(cx);
    });
    let remove = window
        .debug_bounds("seat-chat.attachment-remove-0")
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

#[gpui::test]
async fn rewinding_the_hull_chat_returns_a_message_to_the_composer(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let (_, view, window) = fixture.mount(test_cx);
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    send_hull_message(window, &view, "Hello Hull").await;
    send_hull_message(window, &view, "Continue without a project").await;

    // An agent reply stays, and cancelling changes nothing.
    click_rewind(window, "Rewind to this reply", 0);
    assert_labelled(window, "Rewind to this reply?");
    assert_labelled(window, "Conversation will end here");
    click_debug_bounds(window, "transcript-rewind-cancel");
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("transcript-rewind-confirmation")
            .is_none()
    );
    window.update(|_, cx| assert!(view.read(cx).editor.read(cx).value().is_empty()));

    // A message goes back to the composer, and what followed it leaves the conversation.
    click_rewind(window, "Rewind to this message", 1);
    assert_labelled(window, "Rewind to before this message?");
    click_debug_bounds(window, "transcript-rewind-confirm");
    window
        .condition(&view, |view, cx| {
            view.editor.read(cx).value() == "Continue without a project"
        })
        .await;
    let kept = fixture
        .executor
        .block_on(
            fixture
                .runtime
                .seat_transcript_runs(None, view.read_with(window, |view, _| view.target.seat)),
        )
        .unwrap();
    assert_eq!(kept.len(), 1, "the second exchange left the conversation");
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

/// Clicks the `nth` control (top to bottom) with the accessibility `label`.
fn click_rewind(window: &mut gpui::VisualTestContext, label: &str, nth: usize) {
    window.update(|window, cx| window.draw(cx).clear(cx));
    let mut bounds: Vec<_> = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|snapshot| snapshot.label() == Some(label))
            .map(|snapshot| snapshot.bounds())
            .collect()
    });
    bounds.sort_by(|left, right| left.top().partial_cmp(&right.top()).unwrap());
    window.simulate_click(bounds[nth].center(), Modifiers::default());
}

fn click_debug_bounds(window: &mut gpui::VisualTestContext, id: &'static str) {
    window.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = window.debug_bounds(id).expect("the control is shown");
    window.simulate_click(bounds.center(), Modifiers::default());
}

fn assert_labelled(window: &mut gpui::VisualTestContext, label: &str) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label() == Some(label)),
            "{label} is shown"
        );
    });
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

/// The most recently added file in the view's draft.
fn selected_attachment(view: &SeatView) -> Option<Arc<crate::runtime_data::PendingAttachment>> {
    view.data
        .composer_attachments()
        .get(view.target.project, view.target.seat)
        .pop()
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
        assert!(options.multiple);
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
        .pop()
        .unwrap();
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

/// Where the Hull composer's Send control sits, to follow the composer down the window.
fn composer_send_top(window: &mut gpui::VisualTestContext) -> f32 {
    window.update(|window, cx| window.draw(cx).clear(cx));
    window
        .debug_bounds("seat-chat.send")
        .expect("the Hull composer renders Send")
        .origin
        .y
        .into()
}

async fn first_send_composer_tops(test_cx: &mut gpui::TestAppContext) -> ComposerTops {
    let fixture = HullChatResponseFixture::new();
    let (_, view, window) = fixture.mount(test_cx);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.transcript.read(cx).is_empty_hull_chat()
                && !view.composer_sending
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Hello Hull");
    let welcome = composer_send_top(window);
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_empty_hull_chat()
                && matches!(view.current_run, Ok(None))
                && !view.composer_sending
        })
        .await;
    let first_frame = composer_send_top(window);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let docked = composer_send_top(window);
    window.update(|_, cx| view.update(cx, |view, cx| view.clear_chat(cx)));
    window
        .condition(&view, |view, cx| {
            view.transcript.read(cx).is_empty_hull_chat() && !view.composer_sending
        })
        .await;
    let cleared_first_frame = composer_send_top(window);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let cleared = composer_send_top(window);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    ComposerTops {
        welcome,
        first_frame,
        docked,
        cleared_first_frame,
        cleared,
    }
}

/// The composer's Send top through a first send and then clearing the chat.
struct ComposerTops {
    welcome: f32,
    first_frame: f32,
    docked: f32,
    cleared_first_frame: f32,
    cleared: f32,
}

#[gpui::test]
async fn first_send_from_the_welcome_glides_the_composer_down(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let ComposerTops {
        welcome,
        first_frame,
        docked,
        ..
    } = first_send_composer_tops(test_cx).await;
    assert!(
        first_frame < docked - 1.,
        "it is still on its way down in the first frames: {first_frame} of {docked}"
    );
    assert!(
        docked > welcome + 100.,
        "it settles at the bottom of the chat: {welcome} then {docked}"
    );
}

#[gpui::test]
async fn first_send_docks_the_composer_at_once_with_reduce_motion(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    test_cx.update(|cx| cx.set_reduce_motion(true));
    let tops = first_send_composer_tops(test_cx).await;
    assert!(
        tops.welcome + 100. < tops.first_frame,
        "docked in the first frame"
    );
    assert!((tops.first_frame - tops.docked).abs() < 1.);
    assert!(
        (tops.cleared_first_frame - tops.cleared).abs() < 1.,
        "back at the welcome in the first frame"
    );
}

#[gpui::test]
async fn clearing_the_chat_glides_the_composer_back_up(test_cx: &mut gpui::TestAppContext) {
    crate::theme::prepare_test_app_context(test_cx);
    let tops = first_send_composer_tops(test_cx).await;
    assert!(
        tops.cleared_first_frame > tops.cleared + 1.,
        "it is still on its way up in the first frames: {} of {}",
        tops.cleared_first_frame,
        tops.cleared
    );
    assert!(
        tops.cleared + 100. < tops.docked,
        "it settles in the welcome position: {} then {}",
        tops.docked,
        tops.cleared
    );
}

/// Hides and shows the seat view, as leaving it for another page and returning does.
struct HideableSeat {
    view: Entity<SeatView>,
    hidden: bool,
}

impl Render for HideableSeat {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(!self.hidden, |root| root.child(self.view.clone()))
    }
}

#[gpui::test]
async fn returning_to_a_chat_shows_the_composer_docked_not_gliding(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    let fixture = HullChatResponseFixture::new();
    let target = SeatViewTarget {
        project: None,
        seat: fixture.data.hull_seat_id(),
    };
    let data = fixture.data.clone();
    let draft_path = fixture.root.path().join("composer-draft.json");
    let (page, window) = test_cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            SeatView::new_with_draft_preferences_path(
                data, target, None, draft_path, None, window, cx,
            )
        });
        HideableSeat {
            view,
            hidden: false,
        }
    });
    let view = window.update(|_, cx| page.read(cx).view.clone());
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && view.transcript.read(cx).is_empty_hull_chat()
                && !view.composer_sending
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Hello Hull");
    window.simulate_keystrokes("enter");
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_empty_hull_chat()
        })
        .await;
    let gliding = composer_send_top(window);
    let leave_and_return = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            view.update(cx, |view, cx| view.set_active(false, cx));
            page.update(cx, |page, cx| (page.hidden = true, cx.notify()).1);
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|_, cx| {
            view.update(cx, |view, cx| view.set_active(true, cx));
            page.update(cx, |page, cx| (page.hidden = false, cx.notify()).1);
        });
        composer_send_top(window)
    };
    // Returning in the middle of the glide, and after it, both show the docked composer.
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(1));
    let mid_glide_return = leave_and_return(window);
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let docked = composer_send_top(window);
    let settled_return = leave_and_return(window);
    assert!(gliding < docked - 1., "the glide was under way: {gliding}");
    assert!(
        (mid_glide_return - docked).abs() < 1.,
        "docked at once when returning mid-glide: {mid_glide_return} of {docked}"
    );
    assert!(
        (settled_return - docked).abs() < 1.,
        "docked at once when returning later: {settled_return} of {docked}"
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
