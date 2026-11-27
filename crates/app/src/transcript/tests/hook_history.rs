use super::*;
use crate::seat_view::SeatViewTarget;
use hull_core::{CreateWorkInput, ProjectId, Scope, SeatId, TaskId};
use hull_runtime::{RouteId, SeatMessageExecution};

const MALFORMED: &str = "hook configuration is not valid JSON";
const MISSING_HOOKS: &str = "hook configuration must contain a hooks object";

async fn assert_history(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<TranscriptView>,
    older: RunId,
    newer: RunId,
) {
    window
        .condition(view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == newer && row.message().role() == Role::HookNote)
        })
        .await;
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    window
        .condition(view, |view, _| {
            view.rows
                .iter()
                .any(|row| row.run == older && row.message().role() == Role::HookNote)
        })
        .await;
    window.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let warnings = |run| {
                view.rows
                    .iter()
                    .filter(|row| row.run == run && row.message().role() == Role::HookNote)
                    .map(|row| message_text(row.message()))
                    .collect::<Vec<_>>()
            };
            let older = warnings(older);
            let newer = warnings(newer);
            assert!(
                newer.iter().any(
                    |text| text.contains("project hooks.json") && text.ends_with(MISSING_HOOKS)
                )
            );
            assert!([&older, &newer].into_iter().all(|warnings| {
                warnings
                    .iter()
                    .any(|text| text.contains("user hooks.json") && text.ends_with(MALFORMED))
            }));
            assert!(
                older
                    .iter()
                    .any(|text| text.contains("project hooks.json") && text.ends_with(MALFORMED))
            );
        })
    });
}

#[gpui::test]
async fn transcript_keeps_recorded_hook_warnings_across_runs(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    use hull_runtime::testing::{ScriptedProvider, text_turn};
    let project_root = root.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    std::fs::write(root.path().join("hooks.json"), "{").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let older = RunId::new();
    let newer = RunId::new();
    let scope = Scope::of_project(project);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = ScriptedProvider::new(vec![text_turn("First reply"), text_turn("Second reply")]);
    let runtime = executor.block_on(async {
        let runtime = crate::runtime_data::test_support::scripted_host_runtime(
            root.path(),
            std::sync::Arc::new(provider),
        )
        .await;
        runtime
            .create_project(project, "Hook history".into(), project_root.clone())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Builder".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .register_host_project_context(root.path(), project)
            .await
            .unwrap();

        for (run, hooks) in [(older, "{"), (newer, "{}")] {
            std::fs::write(project_root.join("hooks.json"), hooks).unwrap();
            let task = TaskId::new();
            let message = Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Check hook diagnostics".into(),
                }],
            );
            runtime
                .create_work_with_message(
                    CreateWorkInput {
                        task,
                        scope,
                        title: "Check hooks".into(),
                        outcome: "Record the warnings".into(),
                        done_condition: "Warnings are in the transcript".into(),
                        owner: seat,
                    },
                    message.clone(),
                )
                .await
                .unwrap();
            runtime
                .generate(
                    seat,
                    SeatMessageExecution {
                        run,
                        work: Some((scope, task)),
                        route: RouteId::from("host-wake-test"),
                        max_output_tokens: None,
                    },
                    vec![message],
                    None,
                )
                .await
                .unwrap();
        }
        runtime
    });
    let selected_seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|candidate| candidate.seat == seat)
        .unwrap();
    let data = crate::runtime_data::RuntimeProjectData::for_test(
        runtime,
        executor.handle().clone(),
        project,
        "Hook history",
    );
    let host = data.host_data();
    let target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(
            host,
            target,
            "Builder".into(),
            Some(&selected_seat),
            window,
            cx,
        )
    });
    assert_history(window, &view, older, newer).await;
}
