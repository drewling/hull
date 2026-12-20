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
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Seat view test project",
        root.to_path_buf(),
    );
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    (runtime, data, target, seat)
}

#[gpui::test]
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

/// Navigating while Send is still waiting to hand the message to Runtime keeps the submission in
/// place. Only Runtime's queued acknowledgement makes a switched-away composer safe to clear.
#[gpui::test]
fn switching_before_runtime_acceptance_keeps_the_composer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value("wait for Runtime", window, cx);
            });
            view.record_pending_sent_draft(target, run, "wait for Runtime".into(), Vec::new(), cx);
            view.composer_sending = true;

            // No Runtime request has been issued, so this is the switch-time branch that used
            // to drop a draft solely because the UI was sending.
            view.save_queued_submission_on_switch(window, cx);
            assert_eq!(view.editor.read(cx).value(), "wait for Runtime");
            assert!(
                view.pending_sent_drafts
                    .iter()
                    .any(|pending| pending.run == run)
            );
        });
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

/// If Runtime admits a direct send just after navigation, the detached receipt clears its old
/// saved submission without touching the composer now on screen.
#[gpui::test]
async fn late_direct_send_receipt_clears_the_switched_away_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let other_root = tempfile::tempdir().unwrap();
    let other_runtime = executor
        .block_on(Runtime::open_local(other_root.path()))
        .unwrap();
    let other_project = hull_core::ProjectId::new();
    executor
        .block_on(other_runtime.create_project(
            other_project,
            "Other profile project".into(),
            other_root.path().to_owned(),
        ))
        .unwrap();
    executor
        .block_on(other_runtime.create_seat(
            other_project,
            target.seat,
            "Other profile seat".into(),
            "worker".into(),
        ))
        .unwrap();
    let other_data = RuntimeProjectData::for_test_with_data_dir(
        other_runtime.clone(),
        executor.handle().clone(),
        other_project,
        "Other profile project",
        other_root.path().to_path_buf(),
    );
    let other_seat = executor
        .block_on(other_runtime.seat_view_snapshot(other_project, 10))
        .unwrap()
        .seats
        .pop()
        .unwrap();
    let other_target = SeatViewTarget {
        project: Some(other_project),
        seat: target.seat,
    };
    let submitted = crate::voice_preferences::SeatComposerDraft {
        text: "sent before switch".into(),
        schedule: false,
        token: None,
    };
    executor
        .block_on(runtime.save_composer_draft(
            target.seat,
            hull_store::ComposerDraft {
                text: submitted.text.clone(),
                schedule: submitted.schedule,
                token: submitted.token,
            },
        ))
        .unwrap();
    executor
        .block_on(other_runtime.save_composer_draft(
            target.seat,
            hull_store::ComposerDraft {
                text: submitted.text.clone(),
                schedule: submitted.schedule,
                token: submitted.token,
            },
        ))
        .unwrap();
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data.clone(), seat)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(
                other_data.host_data(),
                other_target,
                Some((other_data.clone(), other_seat)),
                window,
                cx,
            )
            .unwrap();
            view.clear_admitted_draft_after_switch(data.host_data(), target, submitted.clone(), cx);
        });
    });
    window
        .condition(&view, |_, _| {
            executor
                .block_on(runtime.composer_draft(target.seat))
                .unwrap()
                .is_none()
        })
        .await;
    assert_eq!(
        executor
            .block_on(other_runtime.composer_draft(target.seat))
            .unwrap()
            .as_ref()
            .map(|draft| draft.text.as_str()),
        Some("sent before switch"),
        "a receipt from the old profile cannot clear the current profile's draft"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    executor
        .block_on(other_runtime.shutdown(ShutdownMode::Drain))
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
        });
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
async fn image_attachment_is_persisted_and_sent_only_after_explicit_send(
    test_cx: &mut gpui::TestAppContext,
) {
    crate::theme::prepare_test_app_context(test_cx);
    // The reply shows a local image with Markdown.
    let pictures = TempDir::new().unwrap();
    let shown = pictures.path().join("after.png");
    image::RgbaImage::new(600, 300).save(&shown).unwrap();
    let shown = shown.display().to_string();
    let fixture = HullChatResponseFixture::with_turns(
        Some(65_536),
        vec![text_turn(&format!(
            "Here is the grid after the fix:\n\n![grid]({shown})"
        ))],
    );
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
    image::RgbaImage::new(800, 500).save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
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
    // The sent image shows in its message, scaled to fit, and opens over the window.
    let mut thumbnail = None;
    for _ in 0..120 {
        window.update(|window, cx| window.draw(cx).clear(cx));
        thumbnail = window.debug_bounds("transcript-image-0");
        if thumbnail.is_some() {
            break;
        }
        window.run_until_parked();
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
    let thumbnail = thumbnail.expect("the sent image shows in its message");
    // 800 × 500 fits 320 × 240 at 320 × 200, inside a 1 pt border.
    assert_eq!(
        (thumbnail.size.width, thumbnail.size.height),
        (gpui::px(318.), gpui::px(198.))
    );
    window.simulate_click(thumbnail.center(), Modifiers::default());
    let mut opened = false;
    for _ in 0..120 {
        window.run_until_parked();
        opened = window.update(gpui_component::WindowExt::has_active_dialog);
        if opened {
            break;
        }
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
    assert!(opened, "clicking the image opens it");
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(!window.update(gpui_component::WindowExt::has_active_dialog));
    // The closing lightbox still covers the window until its exit finishes.
    window
        .executor()
        .timer(std::time::Duration::from_millis(500))
        .await;

    // The reply's Markdown image is the same bordered thumbnail.
    let selector: &'static str = format!("transcript-markdown-image-{shown}").leak();
    let mut markdown = None;
    for _ in 0..120 {
        window.update(|window, cx| window.draw(cx).clear(cx));
        markdown = window.debug_bounds(selector);
        if markdown.is_some() {
            break;
        }
        window.run_until_parked();
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
    let markdown = markdown.expect("the reply's image shows as a thumbnail");
    // 600 × 300 fits 320 × 240 at 320 × 160, inside a 1 pt border.
    assert_eq!(
        (markdown.size.width, markdown.size.height),
        (gpui::px(318.), gpui::px(158.))
    );
    // Like a sent image, it opens over the window.
    window.simulate_click(markdown.center(), Modifiers::default());
    let mut opened = false;
    for _ in 0..120 {
        window.run_until_parked();
        opened = window.update(gpui_component::WindowExt::has_active_dialog);
        if opened {
            break;
        }
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
    assert!(opened, "clicking the reply's image opens it");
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
            .find(|item| item.visible() && item.label() == Some("Copy text and add files"))
            .expect("mixed recovery names both actions")
            .bounds()
    });
    window.simulate_click(copy.center(), Modifiers::default());
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.editor.read(cx).value().is_empty());
        let attachments = view
            .data
            .composer_attachments()
            .get(view.target.project, view.target.seat);
        assert_eq!(attachments.len(), 2, "Copy keeps both attachment-only drafts");
        assert_eq!(attachments[0].display_name, "newer.png");
        assert!(matches!(&attachments[0].contents, crate::runtime_data::AttachmentContent::Image { bytes, .. } if **bytes == *newer_image));
        assert_eq!(attachments[1].display_name, "draft.png");
        assert!(matches!(&attachments[1].contents, crate::runtime_data::AttachmentContent::Image { bytes, .. } if **bytes == *image));
        assert!(view.failed_sent_drafts.is_empty());
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("Check this"));
        window.draw(cx).clear(cx);
    });
    let remove = window
        .debug_bounds("seat-chat.attachment-remove-0")
        .expect("attachment can be removed");
    window.simulate_click(remove.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            selected_attachment(view)
                .is_some_and(|attachment| attachment.display_name == "draft.png")
        })
        .await;
    assert_eq!(
        fixture.provider.request_count(),
        1,
        "recovering a draft must not resend it"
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
