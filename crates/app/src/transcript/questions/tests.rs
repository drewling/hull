use super::*;
use crate::runtime_data::{RuntimeProjectData, test_support};
use hull_core::{
    CommandId, DecisionResponsePayload, DecisionState, DecisionValue, DomainEvent, MessageId,
    RunState, RunTarget, SeatId, ToolCall, ToolOutcome,
};
use hull_runtime::{AnswerDecisionInput, NewRun, Runtime, RuntimeCommand, Store};

struct Fixture {
    _root: tempfile::TempDir,
    executor: tokio::runtime::Runtime,
    data: RuntimeProjectData,
    first: AnswerDecisionInput,
    second: AnswerDecisionInput,
    target: SeatViewTarget,
}

fn fixture(host: bool) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("questions.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = hull_core::ProjectId::new();
    executor
        .block_on(runtime.submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Questions".into(),
            root: root.path().into(),
        }))
        .unwrap();
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Questions");
    let first = test_support::create_routed_question(&data);
    let second = test_support::create_routed_question(&data);
    let snapshot = executor
        .block_on(data.load_decision_snapshot(vec![project], project, first.answer.decision))
        .unwrap()
        .unwrap();
    let target = SeatViewTarget {
        project: (!host).then_some(project),
        seat: if host {
            SeatId::HULL_LEAD
        } else {
            snapshot.request.origin.requester
        },
    };
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: if host {
                RunTarget::Host
            } else {
                RunTarget::Project {
                    project,
                    task: snapshot.request.origin.task.unwrap(),
                }
            },
            seat: target.seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let call = ToolCallId::new();
    let mut messages = vec![
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(
                ToolCall::new(call, "inbox_question", serde_json::json!({})).unwrap(),
            )],
        ),
        question_message(call, first.answer.decision),
    ];
    messages.extend((0..35).map(|index| {
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: format!("Work update {index}\nMore work continues here."),
            }],
        )
    }));
    messages.push(question_message(ToolCallId::new(), second.answer.decision));
    for message in messages {
        store
            .append_transcript(run, AttemptId::FIRST, message)
            .unwrap();
    }
    store
        .finish_run(
            CommandId::new(),
            run,
            RunState::Completed,
            target.seat,
            None,
        )
        .unwrap();
    Fixture {
        _root: root,
        executor,
        data,
        first,
        second,
        target,
    }
}

fn question_message(call: ToolCallId, decision: DecisionId) -> Message {
    Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(ToolResult::new(
            call,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: serde_json::json!({"decision_id": decision, "outcome": "recorded"})
                        .to_string(),
                }],
            },
        ))],
    )
}

async fn editor_bounds(window: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            return bounds;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "inline answer editor did not load"
        );
        window.executor().timer(Duration::from_millis(10)).await;
    }
}

async fn recorded_answer(
    fixture: &Fixture,
    decision: DecisionId,
    window: &mut gpui::VisualTestContext,
) -> DecisionResponsePayload {
    let project = fixture.data.project();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        window.run_until_parked();
        let history = fixture
            .data
            .load_decision_history(vec![project], project, decision, None)
            .await
            .unwrap();
        if let Some(payload) = history.events.iter().find_map(|event| match &event.event {
            DomainEvent::DecisionAnswered { answer, .. } => Some(answer.payload.clone()),
            _ => None,
        }) {
            return payload;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "answer did not route back"
        );
        window.executor().timer(Duration::from_millis(10)).await;
    }
}

#[gpui::test]
async fn hull_and_seat_question_drafts_and_choices_survive_virtualized_scroll(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    for host in [true, false] {
        let fixture = fixture(host);
        let data = fixture.data.host_data();
        let target = fixture.target;
        let first = fixture.first.answer.decision;
        let second = fixture.second.answer.decision;
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            TranscriptView::new(data, target, "Chat".into(), window, cx)
        });
        window
            .condition(&view, |view, _| view.question_answers.len() == 2)
            .await;
        let original = window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.pause_following_tail();
                view.list.scroll_to_reveal_item(0);
                cx.notify();
                view.question_answers[&first].clone()
            })
        });
        let bounds = editor_bounds(window).await;
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.simulate_input("Keep the draft from the first question");
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.scroll_to_end();
                cx.notify();
            })
        });
        let bounds = editor_bounds(window).await;
        let first_selector =
            Box::leak(format!("inline-question-{:?}", Some(first)).into_boxed_str());
        assert!(
            window.debug_bounds(first_selector).is_none(),
            "first question must actually leave the rendered list"
        );
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.simulate_keystrokes("escape 1");
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.pause_following_tail();
                view.list.scroll_to_reveal_item(0);
                cx.notify();
            })
        });
        editor_bounds(window).await;
        window.update(|_, cx| assert_eq!(view.read(cx).question_answers[&first], original));
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.scroll_to_end();
                cx.notify();
            })
        });
        editor_bounds(window).await;
        let bounds = window.debug_bounds("answer-decision-footer").unwrap();
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        assert_eq!(
            recorded_answer(&fixture, second, window).await,
            DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep".into())
            }
        );
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.list.pause_following_tail();
                view.list.scroll_to_reveal_item(0);
                cx.notify();
            })
        });
        let bounds = editor_bounds(window).await;
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.simulate_keystrokes("secondary-enter");
        assert_eq!(
            recorded_answer(&fixture, first, window).await,
            DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep the draft from the first question".into())
            }
        );
        let snapshot = fixture
            .executor
            .block_on(fixture.data.load_decision_snapshot(
                vec![fixture.data.project()],
                fixture.data.project(),
                first,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.request.state, DecisionState::Answered);
    }
}
