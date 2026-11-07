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
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat view test project".into(),
            root: Some(root.to_owned()),
        }))
        .unwrap();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: seat_id,
            name: "Builder".into(),
            role: "implementer".into(),
        }))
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
        project,
        seat: seat_id,
        epoch: 1,
    };
    (runtime, data, target, seat)
}

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This verifies cleanup and preservation across sequential send outcomes and newer composer or voice work."
)]
fn seat_send_clears_only_after_completed_run_and_preserves_newer_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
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
            view.voice.state = crate::voice_capture::VoiceState::Draft;
            view.voice.previous_text = Some("prior draft".to_owned());
            view.voice.inserted_text = Some("spoken words".to_owned());
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.record_pending_sent_draft(target, failed_run, "spoken words".to_owned());
            view.apply_send_result(Err("temporary send failure".to_owned()), failed_run, cx);
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Draft
            ));
            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
            assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));

            view.composer_sending = true;
            view.apply_send_result(
                Ok(crate::shell::runtime_data::SeatMessageResult::Compacted),
                failed_run,
                cx,
            );

            assert_eq!(view.editor.read(cx).value(), "spoken words");
            assert!(!view.composer_sending);
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Draft
            ));
            assert_eq!(view.voice.previous_text.as_deref(), Some("prior draft"));
            assert_eq!(view.voice.inserted_text.as_deref(), Some("spoken words"));
            assert!(view.voice.context.is_none());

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
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Idle
            ));
            assert!(view.voice.previous_text.is_none());
            assert!(view.voice.inserted_text.is_none());
            assert!(view.voice.context.is_none());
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

    let voice_run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("submitted before capture", window, editor_cx);
            });
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, _| {
            view.record_pending_sent_draft(
                target,
                voice_run,
                "submitted before capture".to_owned(),
            );
        });
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_run_transition(target, voice_run, RunState::Completed, cx);
            view.voice.state = crate::voice_capture::VoiceState::Starting;
        });
    });
    window.run_until_parked();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "submitted before capture");
            assert!(matches!(
                view.voice.state,
                crate::voice_capture::VoiceState::Starting
            ));
        });
    });

    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
fn unknown_seat_status_hides_stop_and_blocks_send_without_losing_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    let run = RunId::new();

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.seat.attention = hull_core::SeatAttention::Unknown;
            view.seat.current_run = ViewAvailability::Available(Some(run));
            assert_eq!(
                crate::fixtures::app_seat_status_for_view(&view.seat),
                crate::fixtures::AppSeatStatus::Unknown
            );
            assert_eq!(view.active_run(), None);
            assert!(view.stop_action(cx).is_none());

            view.refresh_project_home = Some(std::rc::Rc::new(|_, _, _| {}));
            view.provider_recovery = Some(super::super::provider_recovery::Feedback {
                message: "Connect a provider to start work.".to_owned(),
                action_label: "Connect provider".to_owned(),
                actions: vec![
                    super::super::provider_recovery::Action::Connect {
                        route_id: hull_runtime::RouteId::from("openai"),
                        provider_name: "OpenAI",
                    },
                    super::super::provider_recovery::Action::Connect {
                        route_id: hull_runtime::RouteId::from("anthropic"),
                        provider_name: "Anthropic",
                    },
                ],
                blocks_send: true,
            });
            assert!(!view.provider_recovery_blocks_send_now(cx));
            let notice = view
                .recovery_notice(cx)
                .expect("Unknown status has recovery guidance");
            assert_eq!(
                notice.message,
                "Can't tell if Builder is busy right now. Sending is paused."
            );
            assert_eq!(notice.action_label, "Refresh");
            assert_eq!(notice.actions.len(), 1);
            assert_eq!(notice.actions[0].label, "Refresh");
            assert!(notice.muted_message);

            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });
            view.stop_run(target, run, cx);
            view.send_message(cx);

            assert_eq!(view.stop_requested_for, None);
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
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat) = send_test_fixture(root.path(), &executor);
    let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = cx
            .new(|cx| SeatView::new(data.clone(), None, target, seat.clone(), &theme, window, cx));
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());

    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let data = view.data.clone();
            let seat = view.target.seat;
            view.model_picker.update(cx, |picker, cx| {
                picker.set_target(data, Some(seat), cx);
            });
            view.editor.update(cx, |editor, editor_cx| {
                editor.set_value("keep this draft", window, editor_cx);
            });

            assert_eq!(
                view.model_picker.read(cx).first_load_blocker(),
                Some("Waiting for the model to load.")
            );
            view.send_message(cx);

            assert_eq!(view.editor.read(cx).value(), "keep this draft");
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
