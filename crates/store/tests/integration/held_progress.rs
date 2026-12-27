use hull_core::{Message, MessageId, ProjectId, Role, RunId, RunState, RunTarget, SeatId, TaskId};
use hull_store::{CreateTaskWithInput, NewRun, Store};

#[test]
fn held_hull_progress_survives_migration_and_two_reopens_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hull.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = ProjectId::new();
    let sender = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let notice = MessageId::new();
    store
        .create_project(project, "Project", dir.path())
        .unwrap();
    store
        .create_seat(project, sender, "Worker", "worker")
        .unwrap();
    store
        .create_task_with_input(CreateTaskWithInput {
            project,
            task,
            title: "Work".into(),
            owner: sender,
            input: vec![Message::from_text(Role::User, "Work")],
        })
        .unwrap();
    let hull = store.hull_seat_id();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: hull,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .finish_run(run, RunState::Completed, hull, None)
        .unwrap();
    drop(store);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO pending_messages(id,seat_id,task_id,from_seat,from_name,text,created_at) VALUES (?1,?2,?3,?4,'Worker','Partial progress','2026-01-01T00:00:00Z')", rusqlite::params![notice.to_string(), hull.to_string(), task.to_string(), sender.to_string()]).unwrap();
    crate::restore_dropped_schema(&db);
    db.execute_batch(
        // Version 120 predates the task rebuild, which reads both columns.
        "ALTER TABLE tasks ADD COLUMN outcome_audience TEXT CHECK(outcome_audience IN ('user','team'));
         ALTER TABLE tasks ADD COLUMN source_revision_json TEXT;
         ALTER TABLE pending_messages DROP COLUMN is_notice;
         ALTER TABLE runs DROP COLUMN user_joined; ALTER TABLE runs DROP COLUMN continues_run; ALTER TABLE runs DROP COLUMN answer_context; DROP TABLE commands; ALTER TABLE pending_messages DROP COLUMN context; ALTER TABLE pending_messages DROP COLUMN continues_run; ALTER TABLE pending_messages DROP COLUMN decision_id; ALTER TABLE decisions DROP COLUMN continuation_stop;
         ALTER TABLE seats DROP COLUMN unread_reply;
         ALTER TABLE decisions DROP COLUMN about_seat_id;
         DROP TRIGGER waiting_request_stops_with_its_work;
         DROP INDEX tasks_by_parent; DROP INDEX tasks_by_owner_working; DROP INDEX tasks_by_owed_reply;
         ALTER TABLE tasks DROP COLUMN parent; ALTER TABLE tasks DROP COLUMN status; ALTER TABLE tasks DROP COLUMN reply;
         ALTER TABLE tasks ADD COLUMN origin_task TEXT;
         ALTER TABLE tasks DROP COLUMN delivery_requested;
         ALTER TABLE seats DROP COLUMN todo_source_run_id;
         ALTER TABLE seats DROP COLUMN todo_source_task_id;
         ALTER TABLE seats DROP COLUMN context_reading_after;
         DROP INDEX runs_by_task_seat;
         DROP INDEX runs_by_started_at;
         DROP INDEX transcripts_by_created_at;
         DROP INDEX usage_context_readings;
         ALTER TABLE usage DROP COLUMN context_total;
         ALTER TABLE usage DROP COLUMN reported_cache_write;
         ALTER TABLE usage DROP COLUMN reported_cache_read;
         DROP TABLE composer_drafts;
         DROP TABLE work_dismissals;
         CREATE TABLE portable_definition_sources(project_id TEXT);
         CREATE TABLE slices(id TEXT PRIMARY KEY,project_id TEXT,mission_id TEXT,UNIQUE(project_id,mission_id,id));
         ALTER TABLE tasks ADD COLUMN slice_id TEXT;
         ALTER TABLE decisions ADD COLUMN slice_id TEXT;",
    )
    .unwrap();
    db.pragma_update(None, "user_version", 120).unwrap();
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        let transcript = store.transcripts_for_run(run).unwrap();
        let messages: Vec<_> = transcript
            .iter()
            .filter(|entry| entry.message.id() == notice)
            .collect();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].message.sender_label(), Some("Project / Worker"));
        assert!(format!("{:?}", messages[0].message).contains("Partial progress"));
        assert!(store.pending_messages(None).unwrap().is_empty());
    }
}
