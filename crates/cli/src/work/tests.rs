use hull_runtime::ShutdownMode;

#[tokio::test]
async fn missing_work_reports_project_specific_error() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open CLI Runtime");
    let task = hull_core::TaskId::new().to_string();
    let error = super::work_status(&runtime, project, None, &task)
        .await
        .expect_err("missing work must fail");
    assert_eq!(error.to_string(), "work was not found in this project");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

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
async fn failed_work_reports_the_actual_error_without_replay_advice() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = hull_runtime::Runtime::open_local(directory.path())
        .await
        .unwrap();
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    let task = hull_core::TaskId::new();
    let scope = hull_core::Scope::of_project(project);
    runtime
        .create_project(project, "Test".into(), directory.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope,
            title: "Test".into(),
            outcome: "Done".into(),
            done_condition: "Done".into(),
            owner: seat,
        })
        .await
        .unwrap();
    let error = super::start_created_work(
        &runtime,
        super::CreatedWorkContext {
            project,
            task,
            seat,
            scope,
        },
        "Test",
        super::CliWorkRoute {
            route: hull_runtime::RouteId::from("missing"),
            effort: None,
            max_output_tokens: None,
        },
        false,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains(&format!("Work {task} returned an error (run ")),
        "{error}"
    );
    assert!(
        error.contains("requested provider route is not configured"),
        "{error}"
    );
    assert!(!error.contains("before trying again"), "{error}");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn missing_host_route_produces_no_route() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let route = super::configured_work_route(directory.path(), None)
        .await
        .expect("missing provider route is valid");
    assert!(route.is_none());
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
