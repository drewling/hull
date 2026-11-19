use super::*;
use crate::{AttemptId, CommandId, NewRun};
use hull_core::{ContentBlock, Message, MessageId, RunTarget};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::{sync::mpsc, time::Duration};

fn start_run(store: &Store, project: ProjectId, owner: SeatId, task: TaskId) -> RunId {
    store
        .create_seat(
            CommandId::new(),
            project,
            owner,
            &owner.to_string(),
            "worker",
        )
        .unwrap();
    store
        .create_task(CommandId::new(), project, task, "Work", owner)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat: owner,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    run
}

fn start_snapshot_writer(
    store: &Store,
    path: std::path::PathBuf,
    runs: (RunId, RunId),
    newer_run: RunId,
    replacement: String,
) -> std::thread::JoinHandle<()> {
    let (caller_run, target_run) = runs;
    let (ready, wait) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut connection = rusqlite::Connection::open(path).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let transaction = connection.transaction().unwrap();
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
        transaction.execute(
            "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_task_id)
             SELECT ?1,project_id,task_id,seat_id,'completed',route_id,model,started_at,source_task_id
             FROM runs WHERE id=?2", params![newer_run.to_string(), target_run.to_string()],
        ).unwrap();
        transaction.commit().unwrap();
        done.send(()).unwrap();
    });
    let mut triggered = false;
    store
        .with_connection(|connection| {
            connection.authorizer(Some(move |context: AuthContext<'_>| {
                if !triggered
                    && matches!(
                        context.action,
                        AuthAction::Read {
                            table_name: "transcripts",
                            column_name: "sequence"
                        }
                    )
                {
                    triggered = true;
                    ready.send(()).unwrap();
                    completed.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Authorization::Allow
            }))?;
            Ok(())
        })
        .unwrap();
    writer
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
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Project", root.path())
        .unwrap();
    let (caller, worker) = (SeatId::new(), SeatId::new());
    let (caller_task, target_task) = (TaskId::new(), TaskId::new());
    let caller_run = start_run(&store, project, caller, caller_task);
    let target_run = start_run(&store, project, worker, target_task);
    let id = MessageId::new();
    let original = assistant_message(id, "Original result");
    store
        .append_transcript(target_run, AttemptId::FIRST, &original)
        .unwrap();
    store
        .finish_run(target_run, RunState::Completed, worker, None)
        .unwrap();
    let replacement = assistant_message(id, "Concurrent replacement");
    let replacement = serde_json::to_string(&replacement).unwrap();
    let newer_run = RunId::new();
    let writer = start_snapshot_writer(
        &store,
        path,
        (caller_run, target_run),
        newer_run,
        replacement,
    );
    let page = store
        .latest_task_result_page_for_owner(
            caller_run,
            caller,
            project,
            target_task,
            TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    writer.join().unwrap();
    store
        .with_connection(|connection| {
            connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        page,
        TaskResultPage::Text {
            run,
            message,
            text,
            next_cursor: None
        } if run.context.run == target_run && message == id && text == "Original result"
    ));
    assert_eq!(
        store
            .latest_run_for_task(project, target_task)
            .unwrap()
            .unwrap()
            .context
            .run,
        newer_run
    );
    assert!(matches!(
        store.latest_task_result_page_for_owner(
            caller_run,
            caller,
            project,
            target_task,
            TaskResultPageRequest::Start,
        ),
        Err(StoreError::InvalidTransition)
    ));
}
