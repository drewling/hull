//! Todo plan reads routed through Runtime and the shared project read/shutdown tracker.

use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{ProjectId, SeatId, TodoPlanCursor, TodoPlanPage};
use hull_runtime::DecisionReadContext;

impl RuntimeHostData {
    /// Reads one authorized saved-plan page through Runtime for an explicit view request.
    pub(crate) async fn load_seat_todo_plan_page(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        cursor: Option<TodoPlanCursor>,
    ) -> Result<TodoPlanPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && self
                .project_contexts
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            match (
                std::env::var("HULL_CAPTURE_WORK_PLAN").as_deref(),
                cursor.is_some(),
            ) {
                (Ok("loading"), false) => std::future::pending::<()>().await,
                (Ok("continuation-error"), true) => return Err(ProjectLoadError::ExecutorStopped),
                _ => {}
            }
        }
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move {
            let context =
                DecisionReadContext::for_local_detail(project.into_iter().collect(), project)?;
            runtime
                .seat_todo_plan_page_for_user(&context, project, seat, cursor)
                .await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{generate_saved_plan, scripted_host_runtime};
    use super::super::tests::block_on_without_tokio;
    use super::*;
    use hull_core::{RunId, TodoItem, TodoItemId, TodoStatus};
    use hull_runtime::testing::{ScriptedProvider, text_turn, tool_calls_turn};
    use std::{fs, path::PathBuf};
    use uuid::Uuid;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Seeds a durable todo plan, completes its run, then verifies runtime restart reads it."
    )]
    fn seat_view_data_reads_a_persisted_plan_through_runtime() {
        let root: PathBuf = std::env::temp_dir().join(format!("hull-seat-todo-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let mut setup_host = crate::runtime_data::test_support::start_test_host(root.clone())
            .expect("runtime host starts");
        let project = super::super::test_support::create_host_project(&setup_host).project();
        setup_host.shutdown_and_join();
        drop(setup_host);
        let seat = SeatId::new();
        let run = RunId::new();
        let items = vec![
            TodoItem {
                id: TodoItemId::new(),
                title: "Complete the active step".into(),
                status: TodoStatus::InProgress,
                blocked_reason: None,
            },
            TodoItem {
                id: TodoItemId::new(),
                title: "Verify the result".into(),
                status: TodoStatus::Pending,
                blocked_reason: None,
            },
        ];
        let provider = ScriptedProvider::new(vec![
            tool_calls_turn(&[(
                "save-plan",
                "todo",
                serde_json::json!({"action": "replace", "expected_revision": 0, "items": items}),
            )]),
            text_turn("Plan saved"),
        ]);
        let executor = tokio::runtime::Runtime::new().unwrap();
        executor.block_on(async {
            let runtime = scripted_host_runtime(&root, std::sync::Arc::new(provider)).await;
            runtime.pin_project_roots().await.unwrap();
            runtime
                .create_seat(project, seat, "Builder".into(), "implementer".into())
                .await
                .unwrap();
            generate_saved_plan(&runtime, project, seat, run).await;
            runtime
                .shutdown(hull_runtime::ShutdownMode::Drain)
                .await
                .unwrap();
        });

        let mut host = crate::runtime_data::test_support::start_test_host(root.clone())
            .expect("runtime host restarts");
        let data = host
            .selected_project_data()
            .expect("saved project selection");
        assert_eq!(data.project(), project);
        let seat_page =
            block_on_without_tokio(data.load_seat_todo_plan_page(Some(project), seat, None))
                .expect("seat view reads the saved plan page through Runtime");
        assert_eq!(seat_page.project, Some(project));
        assert_eq!(seat_page.seat, seat);
        assert_eq!(seat_page.revision, 1);
        assert_eq!(seat_page.offset, 0);
        assert_eq!(seat_page.total_items, items.len() as u64);
        assert!(seat_page.next_cursor.is_none());
        assert_eq!(seat_page.items, items);
        let transcript = block_on_without_tokio(data.host_data().load_seat_transcript_runs(
            crate::seat_view::SeatViewTarget {
                project: Some(project),
                seat,
            },
        ))
        .expect("seat view reads persisted transcript history through Runtime");
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].run, run);

        host.shutdown_and_join();
        drop(host);
        let _test_result = fs::remove_dir_all(root);
    }
}
