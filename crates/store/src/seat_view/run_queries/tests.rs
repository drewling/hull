use super::*;
use crate::{AttemptId, NewRun};
use hull_core::{ContentBlock, Message, MessageId, Role, RunTarget};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use std::{sync::mpsc, time::Duration};

fn start_run(store: &Store, project: ProjectId, owner: SeatId, task: TaskId) -> RunId {
    store
        .create_seat(project, owner, &owner.to_string(), "worker")
        .unwrap();
    store.create_task(project, task, "Work", owner).unwrap();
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

struct TaskResultSnapshot {
    _root: tempfile::TempDir,
    store: Store,
    project: ProjectId,
    caller: SeatId,
    caller_run: RunId,
    target_task: TaskId,
    target_run: RunId,
    message: MessageId,
    newer_run: RunId,
    writer: std::thread::JoinHandle<()>,
}

impl TaskResultSnapshot {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = Store::open(&path).unwrap();
        let project = ProjectId::new();
        store
            .create_project(project, "Project", root.path())
            .unwrap();
        let (caller, worker) = (SeatId::new(), SeatId::new());
        let (caller_task, target_task) = (TaskId::new(), TaskId::new());
        let caller_run = start_run(&store, project, caller, caller_task);
        let target_run = start_run(&store, project, worker, target_task);
        let message = MessageId::new();
        store
            .append_transcript(
                target_run,
                AttemptId::FIRST,
                &assistant_message(message, "Original result"),
            )
            .unwrap();
        store
            .finish_run(target_run, RunState::Completed, worker, None)
            .unwrap();
        let replacement =
            serde_json::to_string(&assistant_message(message, "Concurrent replacement")).unwrap();
        let newer_run = RunId::new();
        let writer = start_snapshot_writer(
            &store,
            path,
            (caller_run, target_run),
            newer_run,
            replacement,
        );
        Self {
            _root: root,
            store,
            project,
            caller,
            caller_run,
            target_task,
            target_run,
            message,
            newer_run,
            writer,
        }
    }
}

#[test]
fn task_result_page_authorization_and_transcript_use_one_snapshot() {
    let fixture = TaskResultSnapshot::new();
    let page = fixture
        .store
        .latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            TaskResultPageRequest::Start,
        )
        .unwrap()
        .unwrap();
    fixture.writer.join().unwrap();
    fixture
        .store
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
        } if run.context.run == fixture.target_run
            && message == fixture.message
            && text == "Original result"
    ));
    assert_eq!(
        fixture
            .store
            .latest_run_for_task(fixture.project, fixture.target_task)
            .unwrap()
            .unwrap()
            .context
            .run,
        fixture.newer_run
    );
    assert!(matches!(
        fixture.store.latest_task_result_page_for_owner(
            fixture.caller_run,
            fixture.caller,
            fixture.project,
            fixture.target_task,
            TaskResultPageRequest::Start,
        ),
        Err(StoreError::Run(crate::RunErrorKind::InvalidTransition))
    ));
}

#[test]
#[cfg_attr(
    unix,
    expect(
        clippy::too_many_lines,
        reason = "Exercise the atomic Hull-owner authorization and cursor binding contract."
    )
)]
fn hull_task_result_page_requires_hull_live_attempt_and_binds_cursor() {
    #[cfg(not(windows))]
    let root = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let root = crate::cursor_signing::private_test_directory();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(project, "Project", root.path())
        .unwrap();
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
    let hull_run = RunId::new();
    store
        .begin_run(&NewRun {
            id: hull_run,
            target: RunTarget::Host,
            seat: store.hull_seat_id(),
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();

    let first = store.latest_task_result_page_for_hull_owner(
        hull_run,
        AttemptId::FIRST,
        project,
        task,
        TaskResultPageRequest::Start,
    );
    #[cfg(any(unix, windows))]
    {
        let cursor = match first.unwrap().unwrap() {
            TaskResultPage::Scanning { cursor, .. } => cursor,
            TaskResultPage::Text {
                next_cursor: Some(cursor),
                ..
            } => cursor,
            TaskResultPage::Text {
                next_cursor: None, ..
            } => panic!("large result should continue"),
            TaskResultPage::NoResult { .. } => panic!("completed result should be readable"),
        };
        let mut encoded = serde_json::to_value(cursor).unwrap();
        encoded["caller_attempt"] = serde_json::to_value(AttemptId::FIRST.next().unwrap()).unwrap();
        let forged: TaskResultCursor = serde_json::from_value(encoded).unwrap();
        assert!(matches!(
            store.latest_task_result_page_for_hull_owner(
                hull_run,
                AttemptId::FIRST,
                project,
                task,
                TaskResultPageRequest::Continue(forged),
            ),
            Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor))
        ));
    }
    #[cfg(not(any(unix, windows)))]
    assert!(matches!(first, Err(StoreError::UnsupportedPlatform(_))));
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
