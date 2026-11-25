use super::*;
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState,
    Scope, SeatId, TaskId,
};
use hull_runtime::{Runtime, ShutdownMode, Store};

#[gpui::test]
async fn conversation_evidence_shows_text_and_continues_without_json(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(project, "Evidence".into(), root.path().to_owned()))
        .unwrap();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Reviewer".into(), "worker".into()))
        .unwrap();
    let task = TaskId::new();
    executor
        .block_on(runtime.create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Review".into(),
            outcome: "Done".into(),
            done_condition: "Done".into(),
            owner: seat,
            source_revision: None,
        }))
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_runtime::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "test".into(),
            model: "test".into(),
        })
        .unwrap();
    let text = format!("Start {} end", "x".repeat(EVIDENCE_PAGE_CHARS));
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text: text.clone() }],
    )
    .with_sender_label("Reviewer\u{202e}".into());
    let artifact = executor
        .block_on(runtime.write_work_evidence_artifact(project, run, &message))
        .unwrap();
    store
        .declare_work_completed(
            task,
            run,
            AttemptId::FIRST,
            seat,
            "Done".into(),
            vec![artifact.clone()],
        )
        .unwrap();
    store
        .finish_run(run, RunState::Completed, seat, None)
        .unwrap();
    let item = executor
        .block_on(runtime.project_completed_work(
            project,
            hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE,
            0,
        ))
        .unwrap()
        .remove(0);
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Evidence",
    );
    let selection = crate::runtime_data::ProjectSelection::new(project, CommandId::new());
    test_cx.update(crate::theme::init_test_app);
    let (results, window) = test_cx.add_window_view(|_, cx| {
        let mut results = CompletedResults::new(data.clone(), selection, cx);
        results.items = crate::project_home::ProjectHomeSection::Ready(vec![item.clone()]);
        results
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    let outcome = window
        .debug_bounds("completed-result-outcome-more")
        .unwrap();
    window.simulate_click(outcome.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results
                .details
                .get(&task)
                .and_then(|detail| detail.outcome.as_ref())
                .is_some_and(|outcome| {
                    outcome.content == OutcomeContentState::Loaded && !outcome.loading
                })
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let button = window
        .debug_bounds("completed-result-evidence-action")
        .unwrap();
    window.simulate_click(button.center(), gpui::Modifiers::default());
    window
        .condition(&results, |results, _| {
            results
                .evidence_artifact
                .as_ref()
                .is_some_and(|state| state.text.is_some())
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let labels = gpui_kit::base::test_support::snapshots(window);
        assert!(
            labels
                .iter()
                .any(|item| item.label() == Some("Conversation evidence"))
        );
        assert!(labels.iter().any(|item| {
            item.label().is_some_and(|label| {
                label.starts_with("Reviewer: Start ") && !label.contains(" end")
            })
        }));
        assert!(labels.iter().all(|item| {
            item.label()
                .is_none_or(|label| !label.contains(artifact.path.as_str()))
        }));
    });
    let more = window
        .debug_bounds("completed-result-evidence-more")
        .unwrap();
    window.simulate_click(more.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(format!("Reviewer: {text}").as_str()))
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
