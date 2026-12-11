use hull_runtime::ShutdownMode;

#[tokio::test]
async fn work_list_continues_beyond_one_run_lookup_batch() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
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
                    "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![
                        task.to_string(),
                        project.to_string(),
                        title,
                        hull_core::SeatId::new().to_string()
                    ],
                )
                .expect("seed historical task");
            expected.insert((task.to_string(), title));
        }
        transaction.commit().expect("commit task fixture");
    }
    let mut after: Option<String> = None;
    let mut actual = std::collections::BTreeSet::new();
    let mut count = 0;
    loop {
        let result = super::work_list(&runtime, project, None, after.as_deref())
            .await
            .expect("list tasks beyond one batch");
        let works = result["works"].as_array().expect("work list");
        count += works.len();
        actual.extend(works.iter().map(|work| {
            assert!(work["run"].is_null());
            (
                work["task"].as_str().expect("task ID").to_owned(),
                work["title"].as_str().expect("task title").to_owned(),
            )
        }));
        after = result["next_after"].as_str().map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    assert_eq!(count, expected.len(), "no duplicate or missing tasks");
    assert_eq!(actual, expected);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn work_accept_requires_completion_and_reports_acceptance() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open Runtime");
    let task = hull_core::TaskId::new();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite"))
        .expect("open fixture connection");
    connection
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,'Review result',?3)",
            rusqlite::params![
                task.to_string(),
                project.to_string(),
                hull_core::SeatId::new().to_string()
            ],
        )
        .expect("seed task");
    let arguments = vec!["work".into(), "accept".into(), task.to_string()];
    let command = crate::parse_args(&arguments).expect("parse acceptance action");
    let artifacts = directory.path().join("artifacts");
    assert!(
        crate::execute(&runtime, project, &artifacts, &command.command)
            .await
            .is_err()
    );
    connection
        .execute(
            "UPDATE tasks SET state='completed' WHERE id=?1",
            [task.to_string()],
        )
        .expect("seed completed result");
    let accepted = crate::execute(&runtime, project, &artifacts, &command.command)
        .await
        .expect("accept completed work");
    assert_eq!(accepted["status"], "completed");
    assert!(accepted["accepted_at"].is_string());
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn detached_work_without_a_route_reports_why_it_cannot_start() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = crate::open_runtime(directory.path()).await.unwrap();
    let seat = hull_core::SeatId::new();
    runtime
        .create_seat(project, seat, "Reviewer".into(), "reviewer".into())
        .await
        .unwrap();
    let created = super::work_create(
        &runtime,
        project,
        None,
        Some(&seat.to_string()),
        "Review",
        true,
        &directory.path().join("artifacts"),
    )
    .await
    .unwrap();
    assert_eq!(created["status"], "blocked");
    let status = super::work_status(&runtime, project, None, created["task"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(status["status"], "blocked");
    assert_eq!(status["blocked_reason"], created["start_reason"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
