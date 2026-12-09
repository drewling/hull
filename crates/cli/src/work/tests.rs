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

fn seed_pending_task(
    directory: &std::path::Path,
    project: hull_core::ProjectId,
) -> hull_core::TaskId {
    let task = hull_core::TaskId::new();
    rusqlite::Connection::open(directory.join("hull.sqlite"))
        .expect("open fixture connection")
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,'Waited task',?3)",
            rusqlite::params![
                task.to_string(),
                project.to_string(),
                hull_core::SeatId::new().to_string()
            ],
        )
        .expect("seed task");
    task
}

fn set_task_state(directory: &std::path::Path, task: hull_core::TaskId, state: &str) {
    rusqlite::Connection::open(directory.join("hull.sqlite"))
        .expect("open fixture connection")
        .execute(
            "UPDATE tasks SET state=?1 WHERE id=?2",
            rusqlite::params![state, task.to_string()],
        )
        .expect("update task state");
}

#[tokio::test]
async fn work_wait_returns_finished_work_and_fails_cancelled_work() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open Runtime");
    let done = seed_pending_task(directory.path(), project);
    set_task_state(directory.path(), done, "completed");
    let wait = |task: hull_core::TaskId| {
        let (runtime, id) = (&runtime, task.to_string());
        async move {
            super::work_wait(
                runtime,
                project,
                None,
                &id,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
        }
    };
    let finished = wait(done).await.expect("finished work returns at once");
    assert_eq!(finished["status"], "completed");

    let cancelled = seed_pending_task(directory.path(), project);
    set_task_state(directory.path(), cancelled, "cancelled");
    let error = wait(cancelled).await.expect_err("cancelled work fails");
    assert!(error.to_string().contains("cancelled"), "{error}");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn work_status_returns_the_authenticated_automatic_completion_text() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = crate::open_runtime(directory.path()).await.unwrap();
    let (task, owner, run) = (
        hull_core::TaskId::new(),
        hull_core::SeatId::new(),
        hull_core::RunId::new(),
    );
    runtime
        .create_seat(project, owner, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_task(project, task, "Report".into(), owner)
        .await
        .unwrap();
    let message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "Watering complete".into(),
        }],
    );
    let evidence = runtime
        .write_work_evidence_artifact(project, run, &message)
        .await
        .unwrap();
    runtime
        .complete_work_with_evidence(project, task, owner, vec![evidence])
        .await
        .unwrap();

    let status = super::work_status(&runtime, project, None, &task.to_string())
        .await
        .unwrap();
    assert_eq!(status["result"], "Watering complete");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn work_wait_blocks_until_a_change_finishes_the_work_and_stops_on_cancel() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open Runtime");
    let task = seed_pending_task(directory.path(), project);
    let stop = tokio_util::sync::CancellationToken::new();
    let waiting = tokio::spawn({
        let (runtime, stop) = (runtime.clone(), stop.clone());
        async move { super::work_wait(&runtime, project, None, &task.to_string(), stop).await }
    });
    tokio::time::timeout(std::time::Duration::from_millis(300), async {
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    })
    .await
    .expect("pause");
    assert!(!waiting.is_finished(), "pending work keeps waiting");
    stop.cancel();
    let error = waiting.await.unwrap().expect_err("cancel stops the wait");
    assert!(error.to_string().contains("stopped waiting"));
    assert_eq!(
        crate::work::work_status(&runtime, project, None, &task.to_string())
            .await
            .unwrap()["status"],
        "queued",
        "stopping the wait leaves the work alone"
    );

    let waiting = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            super::work_wait(
                &runtime,
                project,
                None,
                &task.to_string(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
        }
    });
    set_task_state(directory.path(), task, "completed");
    // Runtime changes wake the waiter; keep nudging until it has subscribed and re-read.
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut waiting = waiting;
        loop {
            runtime
                .create_seat(
                    project,
                    hull_core::SeatId::new(),
                    "Nudge".into(),
                    "x".into(),
                )
                .await
                .expect("emit a change");
            tokio::select! {
                result = &mut waiting => break result.unwrap(),
                () = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
            }
        }
    })
    .await
    .expect("wait finishes after the change");
    assert_eq!(result.expect("completed")["status"], "completed");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}
