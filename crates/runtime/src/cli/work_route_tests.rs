use crate::{Runtime, ShutdownMode, Store};

#[test]
fn cli_labels_blocked_runs_explicitly() {
    assert_eq!(
        super::run_state_name(hull_core::RunState::Blocked),
        "blocked"
    );
}

#[tokio::test]
async fn work_list_continues_beyond_one_run_lookup_batch() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::cli::open_runtime(directory.path())
        .await
        .expect("open CLI Runtime");
    let mut expected = std::collections::BTreeSet::new();
    {
        let mut connection = rusqlite::Connection::open(directory.path().join("hull.sqlite"))
            .expect("open fixture connection");
        let transaction = connection.transaction().expect("begin fixture transaction");
        for index in 0..10_001 {
            let task = hull_core::TaskId::new();
            let title = format!("Listed task {index}");
            transaction
                .execute(
                    "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
                    rusqlite::params![task.to_string(), project.to_string(), title],
                )
                .expect("seed historical task");
            transaction
                .execute(
                    "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
                    rusqlite::params![
                        hull_core::QueueItemId::new().to_string(),
                        task.to_string(),
                        hull_core::SeatId::new().to_string(),
                    ],
                )
                .expect("seed historical work item");
            expected.insert((task.to_string(), title));
        }
        transaction.commit().expect("commit task fixture");
    }
    let result = super::work_list(&runtime, project, None)
        .await
        .expect("list tasks beyond one batch");
    let works = result["works"].as_array().expect("work list");
    let actual: std::collections::BTreeSet<_> = works
        .iter()
        .map(|work| {
            assert!(work["run"].is_null());
            (
                work["task"].as_str().expect("task ID").to_owned(),
                work["title"].as_str().expect("task title").to_owned(),
            )
        })
        .collect();
    assert_eq!(works.len(), expected.len(), "no duplicate or missing tasks");
    assert_eq!(actual, expected);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn missing_host_route_keeps_work_unstarted() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).expect("open test Store"),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("construct test Runtime");

    let route = super::configured_work_route(&runtime, directory.path())
        .await
        .expect("missing provider route is valid");
    assert!(route.is_none(), "work should remain queued without a route");

    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime workers");
}
