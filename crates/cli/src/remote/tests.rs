use super::*;
use crate::open_runtime;
use hull_core::SeatId;
use hull_runtime::{HostProviderRouteSettings, ShutdownMode};
use std::time::Duration;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|word| (*word).to_owned()).collect()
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
        None,
        runtime.clone(),
        HostProviderRouteSettings::default(),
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
    let set = words(&["seat", &seat.to_string(), "turn-limit", "7"]);
    execute_in_app(&data_dir, &set).await.unwrap().unwrap();
    assert_eq!(
        runtime.seat_turn_limit(seat).await.unwrap(),
        Some(hull_core::SeatTurnLimit::Limited(7))
    );
    let error = execute_in_app(&data_dir, &words(&["seat", "bogus", "turn-limit", "7"]))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "invalid seat ID");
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
        None,
        runtime.clone(),
        HostProviderRouteSettings::default(),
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
        args: words(&["seat", &seat.to_string(), "turn-limit", "9"]),
        cwd: data_dir.clone(),
        prompt: None,
    })
    .unwrap();
    request.push(b'\n');
    stream.write_all(&request).await.unwrap();
    drop(stream);
    tokio::time::timeout(Duration::from_secs(10), async {
        while runtime.seat_turn_limit(seat).await.unwrap()
            != Some(hull_core::SeatTurnLimit::Limited(9))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the request still ran");

    stop.cancel();
    server.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
