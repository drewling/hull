use hull_core::{Actor, AttemptId, CommandId, ProjectId, RunId, RunState, Scope, SeatId, TaskId};
use hull_store::{CreateWorkInput, NewRun, Store};

pub(super) fn seed(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> Result<(), Box<dyn std::error::Error>> {
    for (index, title) in [
        "Check keyboard navigation",
        "Review the release checklist",
        "Verify the welcome screen",
        "Test the project handoff",
        "Review the updated help text",
        "Check saved drafts",
        "Verify the final build",
    ]
    .into_iter()
    .enumerate()
    {
        let task = TaskId::new();
        store.create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None)?,
            title: title.into(),
            outcome: "Ready for your review".into(),
            done_condition: "Reviewed and accepted".into(),
            owner,
            source_revision: None,
        })?;
        let run = RunId::new();
        store.begin_run(&NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "capture".into(),
            model: "capture".into(),
        })?;
        let result = if index == 1 {
            "The release checklist is complete. Keyboard navigation, saved drafts, project handoff, and the welcome screen have been checked. The remaining step is your review of the final build before sharing it with the team."
        } else {
            "The checks passed. Ready for your review."
        };
        store.declare_work_completed(
            CommandId::new(),
            task,
            run,
            AttemptId::FIRST,
            owner,
            result.into(),
            Vec::new(),
        )?;
        store.finish_run(CommandId::new(), run, RunState::Completed, owner, None)?;
        if index >= 5 {
            store.accept_task(task, Actor::User)?;
        }
    }
    Ok(())
}
