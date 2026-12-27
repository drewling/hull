//! Setup shared by the Store's unit tests.

use crate::{PendingMessage, Store};
use hull_core::{
    ContentBlock, CreateWorkInput, Message, MessageId, NewRun, ProjectId, Role, RunId, RunTarget,
    Scope, SeatId, TaskId, Timestamp,
};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, Params, Transaction, types::FromSql};
use std::{path::PathBuf, sync::mpsc, time::Duration};
use tempfile::TempDir;

pub(crate) fn open_store() -> (TempDir, Store) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
    (directory, store)
}

pub(crate) fn add_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    // Each project needs its own root.
    let root = format!("/projects/{project}");
    store
        .create_project(project, "Project", std::path::Path::new(&root))
        .unwrap();
    project
}

pub(crate) fn add_seat(store: &Store, project: ProjectId, name: &str) -> SeatId {
    let seat = SeatId::new();
    store.create_seat(project, seat, name, "worker").unwrap();
    seat
}

pub(crate) fn begin_run(store: &Store, target: RunTarget, seat: SeatId) -> RunId {
    let id = RunId::new();
    store
        .begin_run(&NewRun {
            id,
            target,
            seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    id
}

pub(crate) fn sql(store: &Store, sql: &str, params: impl Params) {
    store
        .with_connection(|connection| Ok(connection.execute(sql, params)?))
        .unwrap();
}

pub(crate) fn scalar<T: FromSql>(store: &Store, sql: &str, params: impl Params) -> T {
    store
        .with_connection(|connection| Ok(connection.query_row(sql, params, |row| row.get(0))?))
        .unwrap()
}

pub(crate) fn pending(
    seat: SeatId,
    from_seat: SeatId,
    work: Option<(ProjectId, TaskId)>,
    text: &str,
) -> PendingMessage {
    PendingMessage {
        id: MessageId::new(),
        seat,
        work,
        from_seat,
        text: text.into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
        context: None,
    }
}

/// The work a pending assignment creates, starting from the framed message the Store derives.
pub(crate) fn framed_work(store: &Store, pending: &PendingMessage) -> CreateWorkInput {
    let (project, task) = pending.work.unwrap();
    let (text, label) = store
        .with_connection(|connection| {
            crate::pending_messages::framed_pending_text(&connection.transaction()?, pending)
        })
        .unwrap();
    CreateWorkInput {
        task,
        scope: Scope::of_project(project),
        title: "Work".into(),
        outcome: pending.text.clone(),
        done_condition: Some("Done".into()),
        owner: pending.seat,
        input: vec![
            Message::new(pending.id, Role::User, vec![ContentBlock::Text { text }])
                .with_sender_label(label),
        ],
    }
}

/// Commits `write` on a second connection when `store` first reads `table.column`, so a read
/// that does not hold one snapshot would see it. Call the returned closure after that read.
pub(crate) fn commit_during_read(
    store: &Store,
    database: PathBuf,
    (table, column): (&'static str, &'static str),
    write: impl FnOnce(&Transaction<'_>) + Send + 'static,
) -> impl FnOnce() {
    let (ready, wait) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut connection = Connection::open(database).unwrap();
        connection.busy_timeout(Duration::from_secs(5)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let transaction = connection.transaction().unwrap();
        write(&transaction);
        transaction.commit().unwrap();
        done.send(()).unwrap();
    });
    let mut triggered = false;
    let hook = move |context: AuthContext<'_>| {
        let reads = matches!(
            context.action,
            AuthAction::Read { table_name, column_name }
                if table_name == table && column_name == column
        );
        if !triggered && reads {
            triggered = true;
            ready.send(()).unwrap();
            completed.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        Authorization::Allow
    };
    store
        .with_connection(|connection| Ok(connection.authorizer(Some(hook))?))
        .unwrap();
    let store = store.clone();
    move || {
        writer.join().unwrap();
        store
            .with_connection(|connection| {
                Ok(connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?)
            })
            .unwrap();
    }
}
