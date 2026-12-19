use super::*;
use crate::open_runtime;
use hull_core::SeatId;
use hull_runtime::ShutdownMode;
use std::time::Duration;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|word| (*word).to_owned()).collect()
}

#[tokio::test]
async fn legacy_warning_precedes_remote_work() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().to_path_buf();
    let (runtime, project) = open_runtime(&data_dir).await.unwrap();
    let seat = SeatId::new();
    runtime
        .create_seat(project, seat, "Builder".into(), "implementer".into())
        .await
        .unwrap();
    rusqlite::Connection::open(data_dir.join("hull.sqlite"))
        .unwrap()
        .execute(
            "UPDATE seats SET max_rounds = 1 WHERE id = ?1",
            [seat.to_string()],
        )
        .unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(data_dir.clone()),
        runtime.clone(),
    ));
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve_cli(
        runtime.clone(),
        contexts,
        data_dir.clone(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !socket_path(&data_dir).exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let stream = UnixStream::connect(socket_path(&data_dir)).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut request = serde_json::to_vec(&Request {
        args: words(&[
            "work",
            "create",
            "--seat",
            &seat.to_string(),
            "warning order",
        ]),
        cwd: data_dir.clone(),
        prompt: None,
        early_warning: true,
    })
    .unwrap();
    request.push(b'\n');
    write.write_all(&request).await.unwrap();
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let warning: Response = serde_json::from_str(&line).unwrap();
    assert_eq!(
        warning.warning.as_deref(),
        Some(hull_runtime::LEGACY_TURN_LIMIT_WARNING)
    );
    assert!(warning.ok.is_none() && warning.error.is_none());
    let status = execute_in_app(&data_dir, &words(&["status"]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status["tasks"], 0);
    write.write_all(b"\n").await.unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let response: Response = serde_json::from_str(&line).unwrap();
    assert!(
        response.ok.is_some(),
        "{}",
        response.error.unwrap_or_default()
    );
    stop.cancel();
    server.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn commands_run_in_the_open_app_and_fall_back_when_it_is_closed() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().to_path_buf();
    let (runtime, project) = open_runtime(&data_dir).await.unwrap();
    let seat = SeatId::new();
    runtime
        .create_seat(project, seat, "Builder".into(), "implementer".into())
        .await
        .unwrap();

    assert_eq!(
        execute_in_app(&data_dir, &words(&["status"]))
            .await
            .unwrap(),
        None
    );

    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(data_dir.clone()),
        runtime.clone(),
    ));
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve_cli(
        runtime.clone(),
        contexts,
        data_dir.clone(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !socket_path(&data_dir).exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let seat_count = runtime
        .seat_view_snapshot(project, 10)
        .await
        .unwrap()
        .seats
        .len();
    let help = execute_pipe_in_app(&data_dir, "/help")
        .await
        .unwrap()
        .unwrap();
    assert!(
        help["answer"]
            .as_str()
            .is_some_and(|answer| answer.contains("Hull CLI slash commands"))
    );
    assert!(
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .len()
            == seat_count
    );

    let status = execute_in_app(&data_dir, &words(&["status", "--json"]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status["seats"], 1 + 1); // the seat plus the project lead
    let local = execute_in_app(&data_dir, &words(&["run"]))
        .await
        .unwrap_err();
    assert!(local.to_string().contains("terminal"));

    // A prompt reaches the app's CLI seat; once connected, the app's answer is final.
    let piped = execute_pipe_in_app(&data_dir, "hello").await.unwrap_err();
    assert!(
        piped.to_string().contains("No provider route"),
        "the app handled the prompt: {piped}"
    );

    let idle_client = tokio::net::UnixStream::connect(socket_path(&data_dir))
        .await
        .unwrap();
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(idle_client);
    assert!(!socket_path(&data_dir).exists());
    assert_eq!(
        execute_in_app(&data_dir, &words(&["status"]))
            .await
            .unwrap(),
        None
    );
    assert_eq!(execute_pipe_in_app(&data_dir, "hello").await.unwrap(), None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_request_finishes_after_its_client_disconnects() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().to_path_buf();
    let (runtime, project) = open_runtime(&data_dir).await.unwrap();
    let seat = SeatId::new();
    runtime
        .create_seat(project, seat, "Builder".into(), "implementer".into())
        .await
        .unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(data_dir.clone()),
        runtime.clone(),
    ));
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve_cli(
        runtime.clone(),
        contexts,
        data_dir.clone(),
        stop.clone(),
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !socket_path(&data_dir).exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let mut stream = UnixStream::connect(socket_path(&data_dir)).await.unwrap();
    let mut request = serde_json::to_vec(&Request {
        args: words(&[
            "work",
            "create",
            "--seat",
            &seat.to_string(),
            "disconnect test",
        ]),
        cwd: data_dir.clone(),
        prompt: None,
        early_warning: false,
    })
    .unwrap();
    request.push(b'\n');
    stream.write_all(&request).await.unwrap();
    drop(stream);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = execute_in_app(&data_dir, &words(&["status"]))
                .await
                .unwrap()
                .unwrap();
            if status["tasks"] == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the request still ran");

    stop.cancel();
    server.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
