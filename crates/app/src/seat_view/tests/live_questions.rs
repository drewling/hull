use super::*;
use crate::runtime_data::test_support;
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use hull_core::{
    Actor, ArtifactRef, ContentBlock, ContentHash, CreateWorkInput, DecisionState, Message,
    MessageId, ProjectId, ProjectRelativePath, Role, SeatId, TaskId, Timestamp,
};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, DeliverSeatMessageInput, SeatMessageExecution,
    WorkExecutionInputV1,
    testing::{text_turn, tool_calls_turn},
};
use std::time::Duration;

#[gpui::test]
async fn question_in_open_project_seat_can_be_answered_and_continues_automatically(
    test_cx: &mut gpui::TestAppContext,
) {
    live_question_continues(test_cx, true).await;
}

#[gpui::test]
async fn question_in_open_hull_chat_can_be_answered_and_continues_automatically(
    test_cx: &mut gpui::TestAppContext,
) {
    live_question_continues(test_cx, false).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "The live question, inline answer, and automatic continuation form one journey."
)]
async fn live_question_continues(test_cx: &mut gpui::TestAppContext, project_seat: bool) {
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
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let original = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Choose a direction".into(),
        }],
    );
    if project_seat {
        executor.block_on(async {
            runtime
                .create_project(
                    CommandId::new(),
                    project,
                    "Inline".into(),
                    root.path().to_owned(),
                )
                .await
                .unwrap();
            runtime
                .create_seat(
                    CommandId::new(),
                    project,
                    seat,
                    "Worker".into(),
                    "worker".into(),
                )
                .await
                .unwrap();
            runtime
                .create_work(CreateWorkInput {
                    task,
                    scope: Scope::of_project(project),
                    title: "Choose a direction".into(),
                    outcome: "Continue".into(),
                    done_condition: "Reply after the answer".into(),
                    owner: seat,
                    source_revision: None,
                })
                .await
                .unwrap();
            let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
                version: 1,
                messages: vec![original.clone()],
            })
            .unwrap();
            let path = ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap();
            let artifact_path = root.path().join("artifacts").join(path.as_str());
            std::fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
            std::fs::write(&artifact_path, &bytes).unwrap();
            runtime
                .set_work_execution_input(
                    project,
                    task,
                    Actor::User,
                    0,
                    ArtifactRef {
                        path,
                        content_hash: ContentHash::sha256(&bytes),
                        media_type: Some("application/json".into()),
                    },
                )
                .await
                .unwrap();
        });
    }
    let data = if project_seat {
        crate::runtime_data::RuntimeHostData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            hull_runtime::HostProviderRouteSettings {
                default_route: Some(route.clone()),
                ..Default::default()
            },
        )
    } else {
        test_support::host_without_projects(runtime.clone(), executor.handle().clone())
    };
    let target = SeatViewTarget {
        project: project_seat.then_some(project),
        seat: if project_seat {
            seat
        } else {
            SeatId::HULL_LEAD
        },
    };
    let project_view = if project_seat {
        let project_data = crate::runtime_data::RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Inline",
        );
        let seat_view = executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .into_iter()
            .find(|item| item.seat == seat)
            .unwrap();
        Some((project_data, seat_view))
    } else {
        None
    };
    let (harness, window) = test_cx.add_window_view({
        let data = data.clone();
        move |window, cx| SeatViewFocusHarness {
            view: SeatView::new(data, target, project_view, window, cx).unwrap(),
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
    let execution = SeatMessageExecution {
        run,
        work: project_seat.then_some((Scope::of_project(project), task)),
        route,
        max_output_tokens: None,
    };
    if project_seat {
        executor
            .block_on(runtime.generate(seat, execution, vec![original], None))
            .unwrap();
    } else {
        let delivery = executor
            .block_on(runtime.send_to_seat(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: target.seat,
                message: original,
                execution,
            }))
            .unwrap();
        executor.block_on(delivery.wait_for_completion()).unwrap();
    }
    let context =
        DecisionReadContext::for_local_user_including_host(target.project.into_iter().collect());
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
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let editor = items
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap();
        assert_eq!(
            editor.focused(),
            Some(true),
            "editor must receive real input focus"
        );
        assert_eq!(editor.value(), Some("North"));
    });
    for key in ["tab", "shift-tab"] {
        window.simulate_keystrokes(key);
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            let editor = items
                .iter()
                .find(|item| item.label() == Some("Your answer"))
                .unwrap();
            assert_eq!(
                editor.value(),
                Some("North"),
                "{key} must not change the draft"
            );
            assert_ne!(editor.focused(), Some(true), "{key} must move focus");
            assert!(window.focused(cx).is_some(), "{key} must focus a control");
        });
        assert_eq!(
            executor
                .block_on(runtime.get_decision(&context, target.project, decision))
                .unwrap()
                .unwrap()
                .snapshot
                .request
                .state,
            DecisionState::Open
        );
        window.simulate_click(editor.center(), Modifiers::default());
    }
    window.simulate_keystrokes("shift-enter");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let editor = items
            .iter()
            .find(|item| item.label() == Some("Your answer"))
            .unwrap();
        assert_eq!(editor.value(), Some("North\n"));
    });
    assert_eq!(
        executor
            .block_on(runtime.get_decision(&context, target.project, decision))
            .unwrap()
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );
    window.simulate_keystrokes("cmd-a");
    window.simulate_input("North");
    window.simulate_keystrokes("secondary-enter");
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(5)));
    loop {
        if executor
            .block_on(runtime.get_decision(&context, target.project, decision))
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
                if event.project == target.project && event.owner == target.seat && event.run != run
                {
                    break event.run;
                }
            };
            loop {
                if runtime
                    .run_record(target.project, continuation)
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
    if project_seat {
        assert!(
            executor
                .block_on(runtime.pending_wakes_due(project, Timestamp::now(), 10))
                .unwrap()
                .is_empty()
        );
    } else {
        assert!(
            executor
                .block_on(runtime.pending_host_wakes_due_page(Timestamp::now(), None, 10))
                .unwrap()
                .wakes
                .is_empty()
        );
    }
    stop.send(()).unwrap();
    executor.block_on(consumer).unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
