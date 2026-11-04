//! Todo plan reads routed through Runtime and the shared project read/shutdown tracker.

use super::{ProjectLoadError, RuntimeProjectData};
use hull_core::{SeatId, TodoPlan};
use hull_runtime::DecisionReadContext;

pub(crate) enum TodoPlanLoadState {
    Loading,
    Ready(TodoPlan),
    Failed(ProjectLoadError),
}

impl RuntimeProjectData {
    /// Reads one seat's persisted plan through the host-authorized Runtime facade.
    pub(crate) async fn load_seat_todo_plan(
        &self,
        seat: SeatId,
    ) -> Result<TodoPlan, ProjectLoadError> {
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(ProjectLoadError::from)?;
                runtime
                    .seat_todo_plan_for_user(&context, project, seat)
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
    use super::super::{MAX_ACTIVE_READS, ReadAdmission, RuntimeHost};
    use super::*;
    use hull_core::{
        Actor, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, OwnerFence,
        ProjectRelativePath, RunContext, RunId, RunState, Scope, SourceRevision, TaskId, Timestamp,
        TodoItem, TodoItemId, TodoPlanContent, TodoStatus,
    };
    use hull_runtime::{ReplaceSeatTodoPlanInput, Store};
    use std::{fs, path::PathBuf, time::Duration};
    use uuid::Uuid;

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "Seeds a durable todo plan, completes its run, then verifies runtime restart reads it."
    )]
    fn seat_view_data_reads_a_persisted_plan_through_runtime() {
        let root: PathBuf = std::env::temp_dir().join(format!("hull-seat-todo-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let mut setup_host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let project = super::super::test_support::create_host_project(&setup_host).project();
        setup_host.shutdown_and_join();
        drop(setup_host);
        let seat = SeatId::new();
        let store = Store::open(root.join("hull.sqlite")).unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Builder", "implementer")
            .unwrap();
        let fence = store
            .acquire_owner(
                project,
                seat,
                "seat-todo-view-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1)),
            )
            .unwrap()
            .fence;
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Finish the saved plan",
                hull_core::QueueItemId::new(),
                seat,
            )
            .unwrap();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("plan.md").unwrap(),
            ContentHash::sha256(b"saved plan"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision.clone()],
                ),
            )
            .unwrap();
        store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "test-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
            )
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
                command_id: CommandId::new(),
                project,
                seat,
                run,
                actor: Actor::Seat(seat),
                fence: OwnerFence::new(seat, fence.generation),
                expected_revision: 0,
                content: TodoPlanContent {
                    items: items.clone(),
                },
            })
            .unwrap()
            .plan;
        store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                fence,
            )
            .unwrap();
        store
            .transition_run(CommandId::new(), run, RunState::Completed, fence)
            .unwrap();
        drop(store);

        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host restarts");
        let data = host
            .selected_project_data()
            .expect("saved project selection");
        assert_eq!(data.project(), project);
        let seat_plan = block_on_without_tokio(data.load_seat_todo_plan(seat))
            .expect("seat view reads the saved plan through Runtime");
        assert_eq!(seat_plan, saved);
        assert_eq!(seat_plan.items, items);
        let transcript = block_on_without_tokio(data.load_seat_transcript_runs(seat))
            .expect("seat view reads persisted transcript history through Runtime");
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].run, run);

        host.shutdown_and_join();
        drop(host);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn simultaneous_empty_seat_reads_wait_for_shared_capacity() {
        let root: PathBuf =
            std::env::temp_dir().join(format!("hull-empty-seat-reads-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).expect("create local SQLite fixture directory");
        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host starts");
        let data = super::super::test_support::create_host_project(&host);
        let project = data.project();
        host.shutdown_and_join();
        drop(data);
        drop(host);

        let seat = SeatId::new();
        let store = Store::open(root.join("hull.sqlite")).expect("open local SQLite fixture");
        store
            .create_seat(CommandId::new(), project, seat, "Empty seat", "implementer")
            .expect("create an empty seat without starting a provider");
        drop(store);

        let mut host = RuntimeHost::start_at(root.clone()).expect("runtime host restarts");
        let data = host
            .selected_project_data()
            .expect("saved project selection");

        let blockers: Vec<_> = (0..MAX_ACTIVE_READS)
            .map(|_| match data.tracker.begin() {
                ReadAdmission::Acquired(guard) => guard,
                ReadAdmission::Busy | ReadAdmission::Closed => {
                    panic!("fixture should have room for read blockers")
                }
            })
            .collect();

        let result = data.executor.block_on(async {
            let reads = async {
                tokio::join!(
                    data.load_seat_transcript_runs(seat),
                    data.load_seat_todo_plan(seat),
                )
            };
            tokio::pin!(reads);

            // The old implementation returns Busy immediately while these slots are held.
            tokio::select! {
                result = &mut reads => Ok(result),
                () = tokio::time::sleep(Duration::from_millis(10)) => {
                    drop(blockers);
                    tokio::time::timeout(Duration::from_secs(3), &mut reads).await
                }
            }
        });

        let (runs, plan) = result.expect("both reads finish after shared capacity is released");
        assert_eq!(runs.expect("empty transcript is readable"), Vec::new());
        assert_eq!(
            plan.expect("empty saved plan is readable").items,
            Vec::new()
        );

        host.shutdown_and_join();
        drop(host);
        let _ = fs::remove_dir_all(root);
    }
}
