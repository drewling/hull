use super::*;

fn send_text(window: &mut gpui::VisualTestContext, view: &gpui::Entity<SeatView>, text: &str) {
    window.simulate_input(text);
    window.update(|_, cx| {
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        });
    });
}

/// A message sent to a busy seat waits in line and can be taken back: the text returns to the
/// composer ahead of a newer draft, and the seat never reads it.
#[gpui::test]
async fn a_queued_message_can_be_taken_back_before_the_seat_reads_it(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 1, Some("wrong database"));
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    send_text(window, &view, "first message");
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(Some(_)))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;

    // The provider holds the first request, so the seat cannot read a queued message before this.
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");

    let correction = "use the wrong database ".repeat(26);
    let correction = correction.trim();
    send_text(window, &view, correction);
    window
        .condition(&view, |view, cx| {
            view.queued_messages.len() == 1
                && view.queued_messages[0].steering
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let run = window.update(|_, cx| view.read(cx).queued_messages[0].run);
    let preview = window.debug_bounds("seat-chat.queue-body-0").unwrap();
    assert!(preview.size.height <= gpui::px(crate::theme::BODY_LINE_HEIGHT * 3.));
    for show in [true, false] {
        let button = window.debug_bounds("seat-chat.queue-toggle-0").unwrap();
        window.simulate_click(button.center(), Modifiers::default());
        window.update(|window, cx| window.draw(cx).clear(cx));
        let height = window
            .debug_bounds("seat-chat.queue-body-0")
            .unwrap()
            .size
            .height;
        assert_eq!(height > preview.size.height, show);
    }
    window.simulate_input("also run the tests");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let take_back = window
        .debug_bounds("seat-chat.take-back-0")
        .expect("a queued message offers Take back")
        .center();

    // The seat reading the message first is reported, and the message stays queued.
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish_take_back(run, Ok(None), window, cx);
        });
    });
    super::settle_toasts(window);
    window.update(|window, cx| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains("already picked this up"))),
            "the notice says the seat already has it"
        );
        assert_eq!(view.read(cx).queued_messages.len(), 1);
    });

    window.simulate_click(take_back, Modifiers::default());
    window
        .condition(&view, |view, cx| {
            // The queue empties when the runtime lets go of the message, before the view gets the text back.
            view.queued_messages.is_empty()
                && view.editor.read(cx).value() == format!("{correction}\n\nalso run the tests")
        })
        .await;

    window
        .condition(&view, |_, _| {
            tokio_runtime
                .block_on(data.runtime.composer_draft(target.seat))
                .ok()
                .flatten()
                .is_some_and(|draft| draft.text == format!("{correction}\n\nalso run the tests"))
        })
        .await;

    reply();
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn steering_a_queued_message_keeps_the_new_draft(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 2, Some("unsent draft"));
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    send_text(window, &view, "first message");
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(Some(_)))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;

    // The provider holds the first request, so the seat cannot read a queued message before this.
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");

    // Queue this send explicitly, then steer it while composing the next draft.
    window.simulate_input("check the staging database");
    window.simulate_keystrokes("cmd-enter");
    window
        .condition(&view, |view, _| {
            view.queued_messages.len() == 1 && !view.composer_sending
        })
        .await;
    window.simulate_input("unsent draft");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let steer = window.debug_bounds("seat-chat.steer-0").unwrap();
    window.simulate_click(steer.center(), Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.queued_messages.iter().any(|message| message.steering)
        })
        .await;
    reply();
    let finish = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the turn continues with the correction");
    finish();
    window
        .condition(&view, |view, _| {
            matches!(view.current_run, Ok(None)) && view.queued_messages.is_empty()
        })
        .await;
    window.update(|_, cx| {
        let seat = view.read(cx);
        assert_eq!(seat.editor.read(cx).value(), "unsent draft");
        assert!(seat.composer_error.is_none());
    });
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

/// Only the user's own waiting message offers Take back; one a teammate sent shows who sent it.
#[gpui::test]
async fn a_teammates_queued_message_names_its_sender_and_cannot_be_taken_back(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 1, Some("wrong database"));
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    send_text(window, &view, "first message");
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(Some(_))))
        .await;
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.queued_messages = ["Your correction", "Check the logs"]
                .into_iter()
                .zip([None, Some("Alpha".to_owned())])
                .map(|(text, sender)| crate::runtime_data::QueuedMessage {
                    run: hull_core::RunId::new(),
                    text: text.into(),
                    steering: false,
                    steerable: sender.is_none(),
                    sender,
                })
                .collect();
            cx.notify();
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.debug_bounds("seat-chat.take-back-0").is_some());
    assert!(window.debug_bounds("seat-chat.steer-0").is_some());
    assert!(window.debug_bounds("seat-chat.steer-1").is_none());
    assert!(
        window.debug_bounds("seat-chat.take-back-1").is_none(),
        "a teammate's message is not the user's to take back"
    );
    reply();
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

/// A message that comes back after the view moved to another chat belongs to the chat it came
/// from: it joins that chat's saved draft and never the composer now on screen.
#[gpui::test]
async fn a_message_that_comes_back_after_a_chat_switch_joins_its_own_chats_draft(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    let origin = SeatViewTarget {
        project: Some(hull_core::ProjectId::new()),
        seat: hull_core::SeatId::new(),
    };
    let project = origin.project.unwrap();
    tokio_runtime
        .block_on(
            data.runtime
                .create_project(project, "Origin".into(), root.path().to_owned()),
        )
        .unwrap();
    tokio_runtime
        .block_on(data.runtime.create_seat(
            project,
            origin.seat,
            "Origin seat".into(),
            "worker".into(),
        ))
        .unwrap();
    // Runtime performs this merge atomically with removing the queued message. The switched
    // view only restores files and a notice; it must never re-merge text or revive the retired
    // preferences.json draft store.
    tokio_runtime
        .block_on(data.runtime.save_composer_draft(
            origin.seat,
            hull_core::ComposerDraft {
                text: "the message\n\ntyped there since".into(),
                schedule: false,
                token: None,
            },
        ))
        .unwrap();
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("typed here");
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.restore_to_saved_draft(
                origin,
                crate::runtime_data::TakenBackMessage {
                    text: "the message".into(),
                    attachments: Vec::new(),
                    missing_files: Vec::new(),
                },
                window,
                cx,
            );
        });
    });
    window.update(|_, cx| assert_eq!(view.read(cx).editor.read(cx).value(), "typed here"));
    let draft = tokio_runtime
        .block_on(data.runtime.composer_draft(origin.seat))
        .unwrap()
        .unwrap();
    assert_eq!(draft.text, "the message\n\ntyped there since");
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

/// Control-Return ends only the running turn: the waiting message is read next, and the seat
/// keeps what the user was typing.
#[gpui::test]
async fn control_return_interrupts_the_turn_and_the_queued_message_runs_next(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::test_wait::RealCondition as _;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    test_cx.update(|cx| {
        cx.set_global(crate::keymap::KeymapState::with_path(
            root.path().join("keymap.json"),
        ));
    });
    let (request_seen, server) =
        crate::runtime_data::test_support::gated_provider(root.path(), 2, None);
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .real_condition(&view, "the idle seat", |view, _| {
            matches!(view.current_run, Ok(None))
        })
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    send_text(window, &view, "first message");
    window
        .real_condition(&view, "the first turn", |view, cx| {
            matches!(view.current_run, Ok(Some(_)))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the first request");
    let first_run = window.update(|_, cx| view.read(cx).current_run.unwrap().unwrap());

    send_text(window, &view, "second message");
    window
        .real_condition(&view, "the queued message", |view, cx| {
            view.queued_messages.len() == 1
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    let queued = window.update(|_, cx| view.read(cx).queued_messages[0].run);
    window.simulate_input("unsent draft");

    window.simulate_keystrokes("ctrl-enter");
    // The provider still holds the first request, so only the interrupt can move the seat on.
    window
        .real_condition(
            &view,
            "Control-Return to start the queued turn",
            move |view, _| matches!(view.current_run, Ok(Some(run)) if run == queued),
        )
        .await;
    drop(reply);
    let reply = request_seen
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the queued message starts a second request");
    reply();
    window
        .real_condition(&view, "the completed turn", |view, _| {
            view.queued_messages.is_empty() && matches!(view.current_run, Ok(None))
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "unsent draft");
    });
    server.join().unwrap();
    let runs = data.load_seat_transcript_runs(target).await.unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|run| run.run == first_run && run.state == Some(hull_core::RunState::Cancelled))
    );
    assert!(
        runs.iter()
            .any(|run| run.run == queued && run.state == Some(hull_core::RunState::Completed))
    );
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn switching_before_the_queue_receipt_does_not_restore_sent_text(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = TempDir::new().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let release = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(vec![text_turn("Done")])
        .with_gate(Arc::new(Notify::new()), release.clone());
    let (runtime, data, other, seat, _) =
        catalog::scripted_model_fixture(root.path(), &executor, Arc::new(provider));
    let host = data.host_data();
    let target = SeatViewTarget {
        project: None,
        seat: host.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(cx, |window, cx| {
        SeatView::new(host.clone(), target, None, window, cx).unwrap()
    });
    let _busy = executor
        .block_on(host.send_seat_message(target, None, "first".into(), RunId::new(), vec![], false))
        .unwrap();
    for return_early in [true, false] {
        let run = RunId::new();
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor
                    .update(cx, |editor, cx| editor.set_value("queued", window, cx));
            })
        });
        window.run_until_parked();
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.record_pending_sent_draft(target, run, "queued".into(), vec![], cx);
                view.composer_sending = true;
            })
        });
        // Hold the receipt until after navigation, while Runtime already owns the row.
        let receipt = executor
            .block_on(host.send_seat_message(target, None, "queued".into(), run, vec![], false))
            .unwrap();
        assert!(matches!(
            receipt,
            crate::runtime_data::SeatMessageResult::Queued(_)
        ));
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(
                    host.clone(),
                    other,
                    Some((data.clone(), seat.clone())),
                    window,
                    cx,
                )
                .unwrap();
            })
        });
        let mut receipt = Some(receipt);
        if !return_early {
            drop(receipt.take());
        }
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(host.clone(), target, None, window, cx)
                    .unwrap();
                assert!(view.editor.read(cx).value().is_empty());
                view.focus_composer(window, cx);
            })
        });
        window.simulate_input("new draft");
        if let Some(receipt) = receipt {
            window.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.apply_send_result(Ok(receipt), run, window, cx);
                })
            });
        }
        let taken = host.take_back_seat_message(run).await.unwrap();
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.finish_take_back(run, Ok(taken), window, cx);
                assert_eq!(view.editor.read(cx).value(), "queued\n\nnew draft");
            })
        });
    }
    release.notify_one();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
