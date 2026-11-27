use super::*;
use crate::runtime_data::{InboxQuery, test_support};
use hull_core::{CommandId, DecisionScope, DecisionState, MessageId, SeatId, Timestamp};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput, ProviderId,
    ProviderRegistration, Route, RouteId, Runtime, SeatMessageExecution,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use std::{sync::Arc, time::Duration};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a failed inline answer, exact-command retry, and the production Host wake consumer together."
)]
async fn inline_host_question_retries_same_command_and_host_consumer_continues_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "host-question",
            "project.ask_user",
            serde_json::json!({"question":"Which direction?", "options":["North", "South"]}),
        )]),
        text_turn("Continuing north"),
    ]));
    let route = RouteId::from("host-inline");
    let provider_id = ProviderId::from("host-inline");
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
                name: "Scripted".into(),
                adapter: provider.clone(),
            }],
        ))
        .unwrap();
    let data = test_support::host_without_projects(runtime.clone(), executor.handle().clone());
    let run = RunId::new();
    let delivery = executor
        .block_on(runtime.send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: SeatId::HULL_LEAD,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Choose a direction".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        ))
        .unwrap();
    executor.block_on(delivery.wait_for_completion()).unwrap();
    let page = executor
        .block_on(data.load_inbox(
            CommandId::new(),
            InboxQuery {
                projects: vec![],
                include_host: true,
            },
            DecisionInboxFilter::WaitingOnYou,
            None,
        ))
        .result
        .unwrap();
    assert_eq!(page.decisions.len(), 1);
    let snapshot = &page.decisions[0];
    assert_eq!(snapshot.request.scope, DecisionScope::Host);
    assert!(
        matches!(snapshot.source, Some(hull_core::DecisionSource::ToolCall { run: source_run, .. }) if source_run == run)
    );
    let decision = snapshot.request.id;
    let project_only = executor
        .block_on(data.load_inbox(
            CommandId::new(),
            InboxQuery {
                projects: vec![],
                include_host: false,
            },
            DecisionInboxFilter::WaitingOnYou,
            None,
        ))
        .result
        .unwrap();
    assert!(project_only.decisions.is_empty());
    assert_eq!(
        executor
            .block_on(data.load_inbox_count(InboxQuery {
                projects: vec![],
                include_host: true
            }))
            .unwrap(),
        1
    );

    use futures_util::{
        StreamExt,
        future::{Either, select},
    };
    let (inbox, inbox_window) = test_cx.add_window_view({
        let data = data.clone();
        move |window, cx| {
            crate::decisions_view::DecisionsView::new_host(
                data,
                DecisionInboxFilter::WaitingOnYou,
                None,
                window,
                cx,
            )
        }
    });
    inbox_window
        .condition(&inbox, |inbox, _| {
            crate::decisions_view::tests::has_row(inbox, decision)
        })
        .await;
    inbox_window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Needs you  1"))
        );
    });

    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view({
        let data = data.clone();
        move |window, cx| {
            let view =
                cx.new(|cx| TranscriptView::new(data, target, "Hull".into(), None, window, cx));
            *mounted.borrow_mut() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
                .flex()
                .flex_col()
        }
    });
    let view = slot.borrow().clone().expect("mounted transcript");
    window
        .condition(&view, |view, _| {
            view.question_answers.contains_key(&decision)
        })
        .await;
    let answer = window.update(|_, cx| view.read(cx).question_answers[&decision].clone());
    let mut updates = window.notifications(&answer);
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(3)));
    let editor = loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            break bounds;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("inline answer view was dropped"),
            Either::Right(_) => panic!("inline answer editor did not load"),
        }
    };
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("North");
    let blocked_reads = test_support::occupy_host_read_slots(&data, window).await;
    window.simulate_keystrokes("secondary-enter");
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    window
        .condition(&answer, |view, _| {
            crate::decisions_view::tests::answer_retry_state(view).is_some()
        })
        .await;
    let (pending_command, answer_focus) = window
        .update(|_, cx| crate::decisions_view::tests::answer_retry_state(answer.read(cx)))
        .expect("failed Host answer retains its exact command and retry focus");
    assert!(
        executor
            .block_on(runtime.get_decision(&context, None, decision))
            .unwrap()
            .is_some_and(|record| record.snapshot.request.state == DecisionState::Open)
    );
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    let mut changes = runtime.subscribe_changes();
    assert!(matches!(
        admitted.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let (stop, consumer) = test_support::start_wake_consumer(&data, route);
    drop(blocked_reads);
    window.update(|window, cx| answer_focus.focus(window, cx));
    window.simulate_keystrokes("r");
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(3)));
    loop {
        if executor
            .block_on(runtime.get_decision(&context, None, decision))
            .unwrap()
            .is_some_and(|record| record.snapshot.request.state == DecisionState::Answered)
        {
            break;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("inline answer view was dropped"),
            Either::Right(_) => panic!("retried inline answer was not saved"),
        }
    }
    let answer_record = executor
        .block_on(runtime.get_decision(&context, None, decision))
        .unwrap()
        .unwrap();
    assert_eq!(
        answer_record.snapshot.request.state,
        DecisionState::Answered
    );
    assert_eq!(
        answer_record.answer.expect("answer is durable").command,
        pending_command
    );
    let answered = executor
        .block_on(data.load_inbox(
            CommandId::new(),
            InboxQuery {
                projects: vec![],
                include_host: true,
            },
            DecisionInboxFilter::Answered,
            None,
        ))
        .result
        .unwrap();
    assert!(
        answered
            .decisions
            .iter()
            .any(|item| item.request.id == decision)
    );
    assert_eq!(
        executor
            .block_on(data.load_inbox_count(InboxQuery {
                projects: vec![],
                include_host: true
            }))
            .unwrap(),
        0
    );
    let continuation = executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Ok(event) = admitted.recv().await
                    && event.project.is_none()
                    && event.owner == SeatId::HULL_LEAD
                {
                    break event;
                }
            }
        })
        .await
        .unwrap()
    });
    assert_ne!(continuation.run, run);
    executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match changes.recv().await {
                    Ok(hull_runtime::RuntimeChange::Run(change))
                        if change.run == continuation.run
                            && change.state == Some(hull_core::RunState::Completed) =>
                    {
                        break;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        panic!("runtime changes closed")
                    }
                }
            }
        })
        .await
        .unwrap();
    });
    stop.send(()).unwrap();
    executor.block_on(consumer).unwrap();
    assert!(
        executor
            .block_on(runtime.pending_host_wakes_due_page(Timestamp::now(), None, 10))
            .unwrap()
            .wakes
            .is_empty()
    );
    assert_eq!(provider.request_count(), 2);
    provider.requests(|requests| assert!(format!("{:?}", requests[1].messages).contains("North")));
}
