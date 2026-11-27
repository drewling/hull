use super::*;
use crate::runtime_data::RuntimeProjectData;
use gpui::AppContext as _;
use hull_core::CreateWorkInput;
use hull_core::{
    ArtifactRef, ContentHash, DecisionState, MessageId, ProjectId, ProjectRelativePath, Scope,
    SeatId, Timestamp,
};
use hull_runtime::{
    DecisionInboxFilter, DecisionReadContext, ProviderId, ProviderRegistration, Route, RouteId,
    Runtime, SeatMessageExecution, WakeDispatchInput, WakeDispatchOutcome, WorkExecutionInputV1,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use std::sync::Arc;

#[gpui::test]
async fn answering_a_project_seat_question_in_its_transcript_continues_once(
    test_cx: &mut gpui::TestAppContext,
) {
    project_seat_question_continues(test_cx, QuestionCase::ActiveWork).await;
}

#[gpui::test]
async fn answering_project_chat_after_completed_work_continues_once(
    test_cx: &mut gpui::TestAppContext,
) {
    project_seat_question_continues(test_cx, QuestionCase::CompletedWork).await;
}

#[gpui::test]
async fn interrupted_question_shows_durable_inline_notice(test_cx: &mut gpui::TestAppContext) {
    project_seat_question_continues(test_cx, QuestionCase::Interrupted).await;
}

#[gpui::test]
async fn inbox_reports_an_interrupted_continuation_without_reopening(
    test_cx: &mut gpui::TestAppContext,
) {
    project_seat_question_continues(test_cx, QuestionCase::InterruptedInbox).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuestionCase {
    ActiveWork,
    CompletedWork,
    Interrupted,
    InterruptedInbox,
}

#[expect(
    clippy::too_many_lines,
    reason = "The mounted question and continuation are one journey."
)]
async fn project_seat_question_continues(test_cx: &mut gpui::TestAppContext, case: QuestionCase) {
    let completed = case != QuestionCase::ActiveWork;
    let interrupted = case == QuestionCase::Interrupted;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    let mut turns = Vec::new();
    if completed {
        turns.push(text_turn("original work completed"));
    }
    turns.extend(vec![
        tool_calls_turn(&[(
            "inline-question",
            "project.ask_user",
            serde_json::json!({"question":"How should I continue?", "options":["Continue", "Stop"]}),
        )]),
        text_turn("continued after answer"),
    ]);
    let provider = Arc::new(ScriptedProvider::new(turns));
    let provider_id = ProviderId::from("inline-provider");
    let route = RouteId::from("inline-route");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut routes = vec![Route::new(
        route.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "inline-model",
        None,
    )];
    let mut providers = vec![ProviderRegistration {
        id: provider_id,
        name: "Scripted".into(),
        adapter: provider.clone(),
    }];
    if case == QuestionCase::InterruptedInbox {
        let id = ProviderId::from("inbox-question-fixture");
        routes.push(Route::new(
            RouteId::from("host-wake-test"),
            id.clone(),
            "https://example.invalid",
            "inline-model",
            None,
        ));
        providers.push(ProviderRegistration {
            id,
            name: "Inbox question fixture".into(),
            adapter: crate::runtime_data::test_support::routed_question_provider(),
        });
    }
    let runtime = executor
        .block_on(Runtime::open_with_providers(root.path(), routes, providers))
        .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = hull_core::TaskId::new();
    executor.block_on(async {
        runtime
            .create_project(project, "Inline".into(), root.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_work(CreateWorkInput {
                task,
                scope: Scope::of_project(project),
                title: "Answer question".into(),
                outcome: "Continue".into(),
                done_condition: "Reply after the answer".into(),
                owner: seat,
            })
            .await
            .unwrap();
    });
    let original = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Original task".into(),
        }],
    );
    let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![original.clone()],
    })
    .unwrap();
    let path = ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap();
    let artifact_path = artifacts.join(path.as_str());
    std::fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    std::fs::write(&artifact_path, &bytes).unwrap();
    let artifact = ArtifactRef {
        path,
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };
    executor
        .block_on(runtime.set_work_execution_input(project, task, 0, artifact))
        .unwrap();
    if completed {
        let finished_run = RunId::new();
        executor
            .block_on(runtime.generate(
                seat,
                SeatMessageExecution {
                    run: finished_run,
                    work: Some((Scope::of_project(project), task)),
                    route: route.clone(),
                    max_output_tokens: Some(32),
                },
                vec![original.clone()],
                None,
            ))
            .unwrap();
        assert_eq!(
            executor
                .block_on(runtime.work_snapshot(project, task, 8))
                .unwrap()
                .state,
            hull_core::TaskState::Completed,
        );
    }
    let run = RunId::new();
    executor
        .block_on(runtime.generate(
            seat,
            SeatMessageExecution {
                run,
                work: Some((Scope::of_project(project), task)),
                route: route.clone(),
                max_output_tokens: Some(32),
            },
            vec![original],
            None,
        ))
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let inbox = executor
        .block_on(runtime.decision_inbox_page(
            &context,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        ))
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = inbox.decisions[0].request.id;
    assert_eq!(inbox.decisions[0].request.origin.requester, seat);
    if completed {
        assert_eq!(inbox.decisions[0].request.origin.task, None);
    }
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 100))
        .unwrap()
        .seats
        .into_iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Inline",
    );
    if case == QuestionCase::InterruptedInbox {
        interrupted_inbox(
            test_cx,
            (&runtime, &executor, &data),
            (root.path(), project, seat, run, decision),
            route,
        )
        .await;
        return;
    }
    let host = data.host_data();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(host, target, "Worker".into(), Some(&seat_view), window, cx)
    });
    window
        .condition(&view, |view, _| {
            view.question_answers.contains_key(&decision)
        })
        .await;
    use futures_util::{
        StreamExt,
        future::{Either, select},
    };
    let answer = window.update(|_, cx| view.read(cx).question_answers[&decision].clone());
    let mut updates = window.notifications(&answer);
    let mut timeout = Box::pin(window.executor().timer(std::time::Duration::from_secs(3)));
    let editor = loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            break bounds;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("inline answer view was dropped"),
            Either::Right(_) => panic!("inline editor did not become ready"),
        }
    };
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("Proceed carefully");
    window.simulate_keystrokes("secondary-enter");
    window
        .condition(&view, |_, _| {
            executor
                .block_on(runtime.get_decision(&context, project, decision))
                .is_ok_and(|record| {
                    record.is_some_and(|record| {
                        record.snapshot.request.state == DecisionState::Answered
                    })
                })
        })
        .await;
    let wakes = executor
        .block_on(runtime.pending_wakes_due(project, Timestamp::now(), 8))
        .unwrap();
    assert_eq!(wakes.len(), 1);
    // Model an unknown response after commit: resend the identical durable command and wake.
    let history = executor
        .block_on(runtime.decision_history_page(&context, project, decision, None))
        .unwrap();
    assert!(
        history
            .items
            .iter()
            .any(|item| { item.kind == hull_core::DecisionActivityKind::Answered })
    );
    let committed = executor
        .block_on(runtime.get_decision(&context, project, decision))
        .unwrap()
        .and_then(|record| record.answer)
        .expect("the inline answer is durable");
    executor
        .block_on(runtime.answer_decision(hull_runtime::AnswerDecisionInput {
            answer: committed,
            owner: None,
            continuation_wake: Some(wakes[0].id),
        }))
        .unwrap();
    let retry_wakes = executor
        .block_on(runtime.pending_wakes_due(project, Timestamp::now(), 8))
        .unwrap();
    assert_eq!(retry_wakes.len(), 1);
    assert_eq!(retry_wakes[0].id, wakes[0].id);
    if interrupted {
        let status = std::process::Command::new("sqlite3")
            .arg(root.path().join("hull.sqlite"))
            .arg(format!(
                "UPDATE runs SET state='interrupted' WHERE id='{run}'"
            ))
            .status()
            .unwrap();
        assert!(status.success());
        let stopped = executor
            .block_on(runtime.dispatch_wake(WakeDispatchInput {
                project: Some(project),
                wake: wakes[0].clone(),
                route: Some(route.clone()),
                effort: None,
                max_output_tokens: None,
            }))
            .unwrap();
        assert!(matches!(
            stopped,
            WakeDispatchOutcome::Stopped {
                reason: hull_core::WakeStopReason::SourceInterrupted,
                ..
            }
        ));
        let source = inbox.decisions[0].source.unwrap();
        let hull_core::DecisionSource::ToolCall {
            run,
            assistant_message,
            call,
            ..
        } = source
        else {
            panic!("question must have a tool source")
        };
        let reopened_data = data.host_data();
        let (reopened, reopened_window) = test_cx.add_window_view(|window, cx| {
            crate::decisions_view::DecisionsView::new_inline(
                reopened_data,
                (Some(project), seat, run, assistant_message, call),
                decision,
                window,
                cx,
            )
        });
        let mut updates = reopened_window.notifications(&reopened);
        let mut timeout = Box::pin(
            reopened_window
                .executor()
                .timer(std::time::Duration::from_secs(3)),
        );
        loop {
            reopened_window.update(|window, cx| window.draw(cx).clear(cx));
            if reopened_window
                .debug_bounds("question-source-interrupted")
                .is_some()
            {
                break;
            }
            match select(updates.next(), timeout).await {
                Either::Left((Some(()), remaining)) => timeout = remaining,
                Either::Left((None, _)) => panic!("inline question was dropped"),
                Either::Right(_) => {
                    let labels = reopened_window.update(|window, _| {
                        gpui_kit::base::test_support::snapshots(window)
                            .iter()
                            .filter_map(|item| item.label().map(str::to_owned))
                            .collect::<Vec<_>>()
                    });
                    panic!("interruption notice did not render; labels={labels:?}");
                }
            }
        }
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
        return;
    }
    if completed {
        let consumer_data = crate::runtime_data::RuntimeHostData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            hull_runtime::HostProviderRouteSettings {
                default_route: Some(route.clone()),
                ..Default::default()
            },
        );
        let mut admitted = hull_runtime::testing::run_starts(&runtime);
        let mut changes = runtime.subscribe_changes();
        let (stop, consumer) =
            crate::runtime_data::test_support::start_wake_consumer(&consumer_data, route.clone());
        executor.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let next = loop {
                    let event = admitted.recv().await.unwrap();
                    if event.project == Some(project) && event.owner == seat {
                        break event.run;
                    }
                };
                loop {
                    if runtime
                        .run_record(Some(project), next)
                        .await
                        .unwrap()
                        .is_some_and(|run| run.state == hull_core::RunState::Completed)
                    {
                        break;
                    }
                    changes.recv().await.unwrap();
                }
            })
            .await
            .expect("project chat wake must complete");
            stop.send(()).unwrap();
            consumer.await.unwrap();
        });
    } else {
        let outcome = executor
            .block_on(runtime.dispatch_wake(WakeDispatchInput {
                project: Some(project),
                wake: wakes[0].clone(),
                route: Some(route),
                effort: None,
                max_output_tokens: Some(32),
            }))
            .unwrap();
        assert!(matches!(outcome, WakeDispatchOutcome::Dispatched { .. }));
    }
    assert_eq!(provider.request_count(), if completed { 3 } else { 2 });
    let messages = provider
        .requests(|requests| requests.last().map(|request| request.messages.clone()))
        .unwrap();
    assert!(messages.iter().any(|message| message.content().iter().any(
        |block| matches!(block, ContentBlock::Text { text } if text.contains("Proceed carefully"))
    )));
    let continuation_run = executor
        .block_on(runtime.latest_run_for_seat(Some(project), seat))
        .unwrap()
        .expect("the continuation run remains the seat's latest run");
    let transcript = executor
        .block_on(runtime.transcript_content_page(
            Some(project),
            continuation_run,
            None,
            100,
            64 * 1024,
        ))
        .unwrap();
    assert!(transcript.blocks.iter().any(|block| {
        block.message.content().iter().any(|content| {
            matches!(content, ContentBlock::Text { text } if text.contains("continued after answer"))
        })
    }));
    assert!(
        executor
            .block_on(runtime.pending_wakes_due(project, Timestamp::now(), 8))
            .unwrap()
            .is_empty()
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[expect(
    clippy::too_many_lines,
    reason = "The mounted Inbox answer and live stop notification form one journey."
)]
async fn interrupted_inbox(
    test_cx: &mut gpui::TestAppContext,
    fixture: (&Runtime, &tokio::runtime::Runtime, &RuntimeProjectData),
    identity: (
        &std::path::Path,
        ProjectId,
        SeatId,
        RunId,
        hull_core::DecisionId,
    ),
    route: RouteId,
) {
    use futures_util::{
        StreamExt,
        future::{Either, select},
    };
    let (runtime, executor, data) = fixture;
    let (root, project, _seat, run, decision) = identity;
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = test_cx.add_window_view(|window, cx| {
        let inbox = cx.new(|cx| {
            crate::decisions_view::DecisionsView::new_host(
                data.host_data(),
                DecisionInboxFilter::WaitingOnYou,
                None,
                window,
                cx,
            )
        });
        *mounted.borrow_mut() = Some(inbox.clone());
        gpui_kit::base::Root::new(inbox, window, cx)
    });
    let inbox = slot.borrow().clone().expect("mounted inbox");
    window.update(|window, cx| {
        inbox.update(cx, |inbox, cx| {
            inbox.open_decision(Some(project), decision, window, cx)
        })
    });
    let mut updates = window.notifications(&inbox);
    let mut timeout = Box::pin(window.executor().timer(std::time::Duration::from_secs(5)));
    let editor = loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            break bounds;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            _ => panic!("Inbox editor did not become ready"),
        }
    };
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("Proceed carefully");
    window.simulate_keystrokes("secondary-enter");
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    window
        .condition(&inbox, |_, _| {
            executor
                .block_on(runtime.get_decision(&context, project, decision))
                .is_ok_and(|record| record.is_some_and(|record| record.answer.is_some()))
        })
        .await;
    let wakes = executor
        .block_on(runtime.pending_wakes_due(project, Timestamp::now(), 8))
        .unwrap();
    assert_eq!(wakes.len(), 1);
    window
        .condition(&inbox, |view, _| {
            crate::decisions_view::tests::answer_settled(view)
        })
        .await;
    let second = crate::runtime_data::test_support::ask_routed_question(data)
        .answer
        .decision;
    window.update(|window, cx| {
        inbox.update(cx, |inbox, cx| {
            inbox.open_decision(Some(project), second, window, cx)
        })
    });
    window
        .condition(&inbox, |view, _| {
            crate::decisions_view::tests::answer_ready(view, second)
        })
        .await;
    window.update(|window, cx| {
        inbox.update(cx, |view, cx| {
            crate::decisions_view::tests::choose_first(view, second, window, cx)
        })
    });
    window
        .condition(&inbox, |_, _| {
            executor
                .block_on(runtime.get_decision(&context, project, second))
                .is_ok_and(|record| record.is_some_and(|record| record.answer.is_some()))
        })
        .await;
    assert!(
        std::process::Command::new("sqlite3")
            .arg(root.join("hull.sqlite"))
            .arg(format!(
                "UPDATE runs SET state='interrupted' WHERE id='{run}'"
            ))
            .status()
            .unwrap()
            .success()
    );
    let stopped = executor
        .block_on(runtime.dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            route: Some(route),
            effort: None,
            max_output_tokens: None,
        }))
        .unwrap();
    assert!(matches!(
        stopped,
        WakeDispatchOutcome::Stopped {
            reason: hull_core::WakeStopReason::SourceInterrupted,
            ..
        }
    ));
    window.update(|_, cx| {
        inbox.update(cx, |inbox, cx| {
            drop(inbox.refresh_external_projects(None, cx))
        })
    });
    let mut updates = window.notifications(&inbox);
    let mut timeout = Box::pin(window.executor().timer(std::time::Duration::from_secs(5)));
    loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if window.debug_bounds("inbox-source-interrupted").is_some() {
            break;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            _ => panic!("Inbox did not show the stopped continuation"),
        }
    }
    let (reopened, reopened_window) = test_cx.add_window_view(|window, cx| {
        crate::decisions_view::DecisionsView::new_host(
            data.host_data(),
            DecisionInboxFilter::Answered,
            None,
            window,
            cx,
        )
    });
    reopened_window
        .condition(&reopened, |view, _| {
            crate::decisions_view::tests::has_row(view, decision)
        })
        .await;
    reopened_window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            crate::decisions_view::tests::select_row(view, decision, window, cx)
        })
    });
    let mut updates = reopened_window.notifications(&reopened);
    let mut timeout = Box::pin(
        reopened_window
            .executor()
            .timer(std::time::Duration::from_secs(5)),
    );
    loop {
        reopened_window.update(|window, cx| window.draw(cx).clear(cx));
        if reopened_window
            .debug_bounds("question-source-interrupted")
            .is_some()
        {
            break;
        }
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            _ => panic!("reopened Answered row did not show the stopped continuation"),
        }
    }
    reopened_window
        .condition(&reopened, |view, _| {
            crate::decisions_view::tests::has_row(view, second)
        })
        .await;
    reopened_window.update(|window, cx| {
        reopened.update(cx, |view, cx| {
            crate::decisions_view::tests::select_row(view, second, window, cx)
        })
    });
    reopened_window
        .condition(&reopened, |view, _| {
            crate::decisions_view::tests::selected_is(view, second)
        })
        .await;
    reopened_window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        reopened_window
            .debug_bounds("question-source-interrupted")
            .is_none(),
        "a different question must not inherit the interruption"
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}
