use super::*;
use crate::runtime_data::test_support;
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use hull_core::{ContentBlock, DecisionState, Message, MessageId, Role, SeatId, Timestamp};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput, SeatMessageExecution,
    testing::{text_turn, tool_calls_turn},
};
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The live question, inline answer, and automatic continuation form one journey."
)]
async fn question_in_open_hull_chat_can_be_answered_and_continues_automatically(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = TempDir::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "live-question",
            "project.ask_user",
            serde_json::json!({"question":"Which direction?", "options":["North", "South"]}),
        )]),
        text_turn("Continuing north"),
    ]));
    let route = RouteId::from("live-route");
    let provider_id = ProviderId::from("live-provider");
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = test_support::host_without_projects(runtime.clone(), executor.handle().clone());
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view({
        let data = data.clone();
        move |window, cx| SeatViewFocusHarness {
            view: SeatView::new(data, target, None, window, cx).unwrap(),
        }
    });
    let transcript = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        transcript(harness.read(cx).view.read(cx))
    });
    let mut updates = window.notifications(&transcript);
    let (stop, consumer) = test_support::start_wake_consumer(&data, route.clone());
    let mut admitted = runtime.subscribe_run_admitted();
    let mut changes = runtime.subscribe_changes();
    let run = RunId::new();
    executor
        .block_on(runtime.send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: target.seat,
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
                route,
                max_output_tokens: None,
            },
        }))
        .unwrap();
    let context = DecisionReadContext::for_local_user_including_host(vec![]);
    let decisions = executor
        .block_on(runtime.decision_inbox_page(
            &context,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        ))
        .unwrap();
    let decision = decisions
        .decisions
        .first()
        .expect("question was recorded")
        .request
        .id;
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(5)));
    let editor = loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            break bounds;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("open transcript was dropped"),
            Either::Right(_) => panic!("question did not appear in the already-open transcript"),
        }
    };
    window.simulate_click(editor.center(), Modifiers::default());
    window.simulate_input("North");
    window.simulate_keystrokes("secondary-enter");
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(5)));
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
            Either::Left((None, _)) => panic!("open transcript was dropped"),
            Either::Right(_) => panic!("inline answer was not recorded"),
        }
    }
    executor.block_on(async {
        // The existing wake consumer scans every five seconds.
        tokio::time::timeout(Duration::from_secs(15), async {
            let continuation = loop {
                let event = admitted.recv().await.unwrap();
                if event.project.is_none() && event.owner == SeatId::HULL_LEAD && event.run != run {
                    break event.run;
                }
            };
            loop {
                if runtime
                    .run_record(None, continuation)
                    .await
                    .unwrap()
                    .is_some_and(|record| record.state == RunState::Completed)
                {
                    break;
                }
                changes.recv().await.unwrap();
            }
        })
        .await
        .expect("automatic continuation must complete");
    });
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(5)));
    loop {
        let visible = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            crate::transcript::tests::settled_copy_target(transcript.read(cx), "Continuing north")
                .is_some()
        });
        if visible {
            break;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("open transcript was dropped"),
            Either::Right(_) => panic!("continuation was not shown in the open transcript"),
        }
    }
    assert_eq!(provider.request_count(), 2);
    provider.requests(|requests| {
        let response = requests[1]
            .messages
            .iter()
            .filter(|message| message.role() == Role::User)
            .flat_map(Message::content)
            .find_map(|block| {
                let ContentBlock::Text { text } = block else {
                    return None;
                };
                let (_, context) =
                    text.split_once("Use this structured response to continue the same work:\n")?;
                serde_json::from_str::<serde_json::Value>(context).ok()
            })
            .expect("continuation includes the structured answer context");
        assert_eq!(response["question"], "Which direction?");
        let payload: hull_core::DecisionResponsePayload =
            serde_json::from_value(response["response"].clone()).unwrap();
        assert_eq!(
            payload,
            hull_core::DecisionResponsePayload::Choose {
                value: hull_core::DecisionValue::Text("North".to_owned()),
            }
        );
    });
    assert!(
        executor
            .block_on(runtime.pending_host_wakes_due_page(Timestamp::now(), None, 10))
            .unwrap()
            .wakes
            .is_empty()
    );
    stop.send(()).unwrap();
    executor.block_on(consumer).unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
