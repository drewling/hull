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
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = match project {
                    Some(project) => DecisionReadContext::for_local_user(vec![project])
                        .map_err(ProjectLoadError::from)?,
                    None => DecisionReadContext::for_local_user_including_host(vec![]),
                };
                runtime
                    .seat_todo_plan_page_for_user(&context, project, seat, cursor)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::block_on_without_tokio;
    use super::*;
    use hull_core::{
        CommandId, RunId, RunState, TaskId, TodoItem, TodoItemId, TodoPlanContent, TodoStatus,
    };
    use hull_runtime::{ReplaceSeatTodoPlanInput, Store};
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
        let store = Store::open(root.join("hull.sqlite")).unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Builder", "implementer")
            .unwrap();
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Finish the saved plan",
                seat,
            )
            .unwrap();
        let run = RunId::new();
        store
            .begin_run(&hull_runtime::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })
            .unwrap();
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
        let saved = store
            .replace_seat_todo_plan(ReplaceSeatTodoPlanInput {
                seat,
                run,
                attempt: hull_core::AttemptId::FIRST,
                owner: seat,
                expected_revision: 0,
                content: TodoPlanContent {
                    items: items.clone(),
                },
            })
            .unwrap();
        store
            .finish_run(run, RunState::Completed, seat, None)
            .unwrap();
        drop(store);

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
        assert_eq!(seat_page.revision, saved.revision);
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
