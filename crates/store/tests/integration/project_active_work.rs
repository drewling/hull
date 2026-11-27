use hull_core::CreateWorkInput;
use hull_core::{ProjectId, Scope, SeatId, TaskId};
use hull_store::{NewRun, Store};
use tempfile::TempDir;

#[test]
fn active_work_lists_all_work_for_the_project() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_project = ProjectId::new();
    let project_root = directory.path().join("project");
    let other_root = directory.path().join("other");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&other_root).unwrap();
    create_project(&store, project, "Hull", &project_root);
    create_project(&store, other_project, "Other", &other_root);
    create_seat(&store, project, seat, "Builder", "implementer");

    let run_task = TaskId::new();
    for index in 0..9 {
        store
            .create_work(CreateWorkInput {
                task: if index == 0 { run_task } else { TaskId::new() },
                scope: Scope::new(project, None, None).unwrap(),
                title: if index == 8 {
                    "é".repeat(300)
                } else {
                    format!("Active task {index}")
                },
                outcome: "Complete the requested work".to_owned(),
                done_condition: "The result is verified".to_owned(),
                owner: seat,
            })
            .unwrap();
    }
    let run = begin_run(
        &store,
        hull_core::RunTarget::Project {
            project,
            task: run_task,
        },
        seat,
    );
    assert_bounded_pages(&store, (run, seat), project);
    let page = store.project_active_work(project).unwrap();
    assert_complete_projection(&page, project, seat);
    assert!(
        store
            .project_active_work(other_project)
            .unwrap()
            .items
            .is_empty()
    );
    assert_oversized_cancellation_rejected(
        &store,
        project,
        page.items.first().unwrap().task,
        (run, seat),
        &directory,
    );
}

#[test]
fn active_work_tool_page_authorizes_host_run_for_explicit_target_project() {
    let (directory, store, connection, _source_project, owner) = super::project_free_lead_fixture();
    let project = ProjectId::new();
    let root = directory.path().join("target-project");
    std::fs::create_dir(&root).unwrap();
    create_project(&store, project, "Target", &root);
    let target_seat = SeatId::new();
    create_seat(&store, project, target_seat, "Target seat", "worker");
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Cross-project task".to_owned(),
            outcome: "Complete it".to_owned(),
            done_condition: "Verified".to_owned(),
            owner: target_seat,
        })
        .unwrap();
    let run = begin_run(&store, hull_core::RunTarget::Host, owner);

    let page = store
        .project_tool_active_work_page_for_run_owner((run, owner), project, None, 10)
        .unwrap();
    assert_eq!(page.work.items.len(), 1);
    assert_eq!(page.work.items[0].task, task);

    let prefix = format!("{}é", "🧭".repeat(255));
    connection
        .execute(
            "UPDATE tasks SET title=?2 WHERE id=?1",
            rusqlite::params![
                task.to_string(),
                format!("{prefix}{}", "x".repeat(1_048_577))
            ],
        )
        .unwrap();
    let page = store
        .project_tool_active_work_page_for_run_owner((run, owner), project, None, 10)
        .unwrap();
    assert_eq!(page.work.items[0].title, prefix);
    assert!(page.item_metadata[0].1);

    connection
        .execute(
            "UPDATE tasks SET title=?2 WHERE id=?1",
            rusqlite::params![task.to_string(), "A\0B"],
        )
        .unwrap();
    let page = store
        .project_tool_active_work_page_for_run_owner((run, owner), project, None, 10)
        .unwrap();
    assert_eq!(page.work.items[0].title, "A");
    assert!(page.item_metadata[0].1);
}

fn create_project(store: &Store, id: ProjectId, name: &str, root: &std::path::Path) {
    store.create_project(id, name, root).unwrap();
}

fn create_seat(store: &Store, project: ProjectId, seat: SeatId, name: &str, role: &str) {
    store.create_seat(project, seat, name, role).unwrap();
}

fn begin_run(store: &Store, target: hull_core::RunTarget, seat: SeatId) -> hull_core::RunId {
    let id = hull_core::RunId::new();
    store
        .begin_run(&NewRun {
            id,
            target,
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    id
}

fn assert_complete_projection(
    page: &hull_core::ProjectActiveWorkPage,
    project: ProjectId,
    seat: SeatId,
) {
    assert_eq!(page.items.len(), 9);
    assert!(!page.has_more);
    assert!(
        page.items
            .iter()
            .all(|item| item.scope == Some(Scope::new(project, None, None).unwrap()))
    );
    assert!(page.items.iter().all(|item| item.pending_obligations
        == Ok(hull_core::PendingWorkObligations {
            count: 1,
            owner_seat_ids: vec![seat]
        })));
}

fn assert_bounded_pages(store: &Store, caller: (hull_core::RunId, SeatId), project: ProjectId) {
    let first = store
        .project_tool_active_work_page_for_run_owner(caller, project, None, 4)
        .unwrap();
    assert_eq!(first.work.items.len(), 4);
    let next = first.next_after.expect("more active work has a cursor");
    let second = store
        .project_tool_active_work_page_for_run_owner(caller, project, Some(next), 4)
        .unwrap();
    assert_eq!(second.work.items.len(), 4);
    let last = store
        .project_tool_active_work_page_for_run_owner(caller, project, second.next_after, 4)
        .unwrap();
    assert_eq!(last.work.items.len(), 1);
    assert_eq!(last.next_after, None);
    let ids: std::collections::HashSet<_> = first
        .work
        .items
        .iter()
        .chain(&second.work.items)
        .chain(&last.work.items)
        .map(|item| item.task)
        .collect();
    assert_eq!(
        ids.len(),
        9,
        "pages must not repeat or silently omit work in a stable project"
    );
    let pages = [&first, &second, &last];
    let shortened = pages
        .iter()
        .flat_map(|page| page.work.items.iter().zip(&page.item_metadata))
        .filter(|(_, (_, truncated))| *truncated)
        .collect::<Vec<_>>();
    assert_eq!(shortened.len(), 1);
    assert_eq!(shortened.first().unwrap().0.title.chars().count(), 256);
    assert!(first.work.items.iter().all(|item| item.scope
        == Some(Scope::new(project, None, None).unwrap())
        && item.pending_obligations
            == Ok(hull_core::PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![caller.1]
            })));
}

fn assert_embedded_nul_marked(
    connection: &rusqlite::Connection,
    store: &Store,
    caller: (hull_core::RunId, SeatId),
    project: ProjectId,
    task: TaskId,
) {
    connection
        .execute(
            "UPDATE tasks SET title=?1 WHERE id=?2",
            rusqlite::params!["prefix\0hidden", task.to_string()],
        )
        .unwrap();
    let page = store
        .project_tool_active_work_page_for_run_owner(caller, project, None, 100)
        .unwrap();
    let (item, (_, truncated)) = page
        .work
        .items
        .iter()
        .zip(&page.item_metadata)
        .find(|(item, _)| item.task == task)
        .unwrap();
    assert_eq!(item.title, "prefix");
    assert!(
        *truncated,
        "embedded NUL must not silently hide title suffixes"
    );
}

fn assert_oversized_cancellation_scalar_rejected(
    connection: &rusqlite::Connection,
    store: &Store,
    caller: (hull_core::RunId, SeatId),
    project: ProjectId,
    task: TaskId,
) {
    for column in [
        "cancellation_declared_at",
        "cancellation_source_task_id",
        "cancellation_source_run_id",
    ] {
        let sql = format!("UPDATE tasks SET {column}=?1 WHERE id=?2");
        let old: String = connection
            .query_row(
                &format!("SELECT {column} FROM tasks WHERE id=?1"),
                [task.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        connection
            .execute(
                &sql,
                rusqlite::params!["x".repeat(10_000), task.to_string()],
            )
            .unwrap();
        assert!(
            matches!(
                store.project_tool_active_work_page_for_run_owner(caller, project, None, 100),
                Err(hull_store::StoreError::Read(
                    hull_store::ReadErrorKind::LimitExceeded
                ))
            ),
            "oversized {column} must fail closed"
        );
        connection
            .execute(&sql, rusqlite::params![old, task.to_string()])
            .unwrap();
    }
}

fn assert_oversized_cancellation_rejected(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    caller: (hull_core::RunId, SeatId),
    directory: &TempDir,
) {
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    // Simulate oversized persisted data while retaining the authorized run.
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    assert_embedded_nul_marked(&connection, store, caller, project, task);
    connection
        .execute(
            "UPDATE tasks SET cancellation_revision=1,cancellation_reason=?1,cancellation_source_task_id=?2,cancellation_source_run_id=?3,cancellation_source_attempt=1,cancellation_actor_json=?4,cancellation_declared_at='2025-01-01T00:00:00Z',cancellation_evidence_json='[]' WHERE id=?2",
            rusqlite::params![
                "Cancelled for review",
                task.to_string(),
                hull_core::RunId::new().to_string(),
                r#"{"kind":"system"}"#
            ],
        )
        .unwrap();
    let page = store
        .project_tool_active_work_page_for_run_owner(caller, project, None, 100)
        .unwrap();
    let item = page
        .work
        .items
        .iter()
        .find(|item| item.task == task)
        .unwrap();
    assert_eq!(
        item.cancellation.as_ref().unwrap().reason,
        "Cancelled for review"
    );
    assert!(item.pending_obligations.is_ok());
    assert_oversized_cancellation_scalar_rejected(&connection, store, caller, project, task);
    connection
        .execute(
            "UPDATE tasks SET cancellation_reason=?1 WHERE id=?2",
            rusqlite::params!["x".repeat(64 * 1024 + 1), task.to_string()],
        )
        .unwrap();
    assert!(
        matches!(
            store.project_tool_active_work_page_for_run_owner(caller, project, None, 100),
            Err(hull_store::StoreError::Read(
                hull_store::ReadErrorKind::LimitExceeded
            ))
        ),
        "oversized cancellation details must fail rather than silently disappear"
    );
}
