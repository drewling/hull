use super::*;
use crate::AttemptId;
use crate::test_support::{add_project, begin_run, commit_during_read, open_store};
use hull_core::{ContentBlock, Message, MessageId, Role, RunState, RunTarget};

fn start_run(store: &Store, project: ProjectId, owner: SeatId, task: TaskId) -> RunId {
    store
        .create_seat(project, owner, &owner.to_string(), "worker")
        .unwrap();
    store.create_task(project, task, "Work", owner).unwrap();
    begin_run(store, RunTarget::Project { project, task }, owner)
}

fn assistant_message(id: MessageId, text: &str) -> Message {
    Message::new(
        id,
        Role::Assistant,
        vec![ContentBlock::Text { text: text.into() }],
    )
}

#[test]
fn task_result_page_authorization_and_transcript_use_one_snapshot() {
    let (directory, store) = open_store();
    let project = add_project(&store);
    let (caller, worker) = (SeatId::new(), SeatId::new());
    let (caller_task, target_task) = (TaskId::new(), TaskId::new());
    let caller_run = start_run(&store, project, caller, caller_task);
    let target_run = start_run(&store, project, worker, target_task);
    let message = MessageId::new();
    let original = assistant_message(message, "Original result");
    store
        .append_transcript(target_run, AttemptId::FIRST, &original)
        .unwrap();
    store
        .finish_run(target_run, RunState::Completed, worker, None)
        .unwrap();
    let replacement =
        serde_json::to_string(&assistant_message(message, "Concurrent replacement")).unwrap();
    let newer_run = RunId::new();
    let finish_write = commit_during_read(
        &store,
        directory.path().join("store.sqlite3"),
        ("run_final_replies", "message_id"),
        move |transaction| {
            transaction
                .execute(
                    "UPDATE runs SET state='completed' WHERE id=?1",
                    [caller_run.to_string()],
                )
                .unwrap();
            transaction
                .execute(
                    "UPDATE transcripts SET message_json=?1 WHERE run_id=?2 AND sequence=0",
                    params![replacement, target_run.to_string()],
                )
                .unwrap();
            transaction
                .execute(
                    "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_task_id)
                     SELECT ?1,project_id,task_id,seat_id,'completed',route_id,model,started_at,source_task_id
                     FROM runs WHERE id=?2",
                    params![newer_run.to_string(), target_run.to_string()],
                )
                .unwrap();
        },
    );
    let read = || {
        store.latest_task_result_page_for_owner(
            caller_run,
            caller,
            project,
            target_task,
            TaskResultPageRequest::Start,
        )
    };
    let page = read().unwrap().unwrap();
    finish_write();
    assert!(matches!(
        page,
        TaskResultPage::Text {
            run,
            message: read_message,
            text,
            next_cursor: None
        } if run.context.run == target_run
            && read_message == message
            && text == "Original result"
    ));
    let latest = store.latest_run_for_task(project, target_task).unwrap();
    assert_eq!(latest.unwrap().context.run, newer_run);
    assert!(matches!(
        read(),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}

#[test]
fn hull_task_result_page_requires_hull_live_attempt_and_binds_cursor() {
    let (_directory, store) = open_store();
    let project = add_project(&store);
    let worker = SeatId::new();
    let task = TaskId::new();
    let worker_run = start_run(&store, project, worker, task);
    let message = MessageId::new();
    store
        .append_transcript(
            worker_run,
            AttemptId::FIRST,
            &assistant_message(message, &"large result ".repeat(1200)),
        )
        .unwrap();
    store
        .finish_run(worker_run, RunState::Completed, worker, None)
        .unwrap();
    let hull_run = begin_run(&store, RunTarget::Host, store.hull_seat_id());

    let first = store
        .latest_task_result_page_for_hull_owner(
            hull_run,
            AttemptId::FIRST,
            project,
            task,
            TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    let TaskResultPage::Text {
        next_cursor: Some(cursor),
        ..
    } = first
    else {
        panic!("large result should continue")
    };
    // A token minted for the Hull caller must not read as a project-owner caller.
    assert!(
        store
            .latest_task_result_page_for_owner(
                hull_run,
                worker,
                project,
                task,
                TaskResultPageRequest::Continue(cursor),
            )
            .is_err()
    );
    assert!(matches!(
        store.latest_task_result_page_for_hull_owner(
            hull_run,
            AttemptId::FIRST.next().unwrap(),
            project,
            task,
            TaskResultPageRequest::Start,
        ),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
    assert!(matches!(
        store.latest_task_result_page_for_hull_owner(
            worker_run,
            AttemptId::FIRST,
            project,
            task,
            TaskResultPageRequest::Start,
        ),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));
}
