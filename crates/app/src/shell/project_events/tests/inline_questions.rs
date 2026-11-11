use super::*;
use crate::runtime_data::{RuntimeHost, test_support};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, ToolCallId,
    ToolOutcome, ToolResult,
};
use hull_runtime::NewRun;

fn seed_host_question(store: &Store, decision: DecisionId) {
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    ToolCallId::new(),
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text:
                                serde_json::json!({"decision_id": decision, "outcome": "recorded"})
                                    .to_string(),
                        }],
                    },
                ))],
            ),
        )
        .unwrap();
    store
        .finish_run(
            CommandId::new(),
            run,
            RunState::Completed,
            SeatId::HULL_LEAD,
            None,
        )
        .unwrap();
}

async fn wait_for_question_state(window: &mut gpui::VisualTestContext, selector: &'static str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        if window.debug_bounds(selector).is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "question did not reach {selector}"
        );
        window.executor().timer(Duration::from_millis(10)).await;
    }
}

fn seeded_question_host() -> (
    tempfile::TempDir,
    std::sync::Arc<RuntimeHost>,
    ProjectId,
    ProjectId,
    hull_runtime::AnswerDecisionInput,
) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let owner = ProjectId::new();
    let unrelated = ProjectId::new();
    for project in [owner, unrelated] {
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: project.to_string(),
                root: root.path().to_path_buf(),
            }))
            .unwrap();
    }
    let owner_data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        owner,
        "Question owner",
    );
    let answer = test_support::create_routed_question(&owner_data);
    let decision = answer.answer.decision;
    seed_host_question(&store, decision);
    drop(owner_data);
    drop(runtime);
    drop(store);
    drop(executor);
    let host = std::sync::Arc::new(RuntimeHost::start_at(root.path().to_path_buf()).unwrap());
    (root, host, owner, unrelated, answer)
}

#[gpui::test]
async fn global_events_refresh_hull_questions_outside_the_selected_project(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    for selected in [false, true] {
        let (_root, host, owner, unrelated, answer) = seeded_question_host();
        let decision = answer.answer.decision;
        let data = host.data();
        let owner_data = data.for_project(owner, "Question owner");
        let (harness, window) = test_cx.add_window_view(shell_harness_view);
        window.update(|window, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.runtime_host = Some(host.clone());
                shell.runtime_data = selected.then(|| data.for_project(unrelated, "Other project"));
                shell.request_project_list(cx);
                shell.open_hull_conversation(window, cx);
            });
        });
        wait_for_question_state(window, "inbox-answer-editor").await;
        window
            .condition(&harness, |harness, cx| {
                !harness
                    .shell
                    .read(cx)
                    .sidebar
                    .read(cx)
                    .projects()
                    .is_empty()
            })
            .await;
        let bounds = window.debug_bounds("inbox-answer-editor").unwrap();
        window.simulate_click(bounds.center(), gpui::Modifiers::default());
        window.simulate_input("Retain this draft when answered elsewhere");
        owner_data.answer_decision(answer).await.unwrap();
        wait_for_question_state(window, "inline-question-state-Answered").await;
        assert!(window.debug_bounds("inbox-answer-editor").is_none());
        window.simulate_keystrokes("secondary-enter");
        let history = data
            .load_decision_history(vec![owner], owner, decision, None)
            .await
            .unwrap();
        assert_eq!(
            history
                .events
                .iter()
                .filter(|event| matches!(event.event, DomainEvent::DecisionAnswered { .. }))
                .count(),
            1
        );
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert_eq!(
                shell.runtime_data.as_ref().map(|data| data.project()),
                selected.then_some(unrelated)
            );
            assert!(shell.project_event_task.is_none());
        });
    }
}
