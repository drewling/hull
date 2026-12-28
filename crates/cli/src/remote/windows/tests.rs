use super::*;
use crate::{
    open_runtime,
    remote::{execute_in_app, execute_pipe_in_app},
};
use hull_core::SeatId;
use hull_runtime::ShutdownMode;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::ServerOptions;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn quick_entry_paths_follow_the_callers_directory() {
    let directory = tempfile::tempdir().unwrap();
    let absolute = directory.path().join("already-absolute.txt");
    let request = QuickEntryRequest {
        paths: vec![PathBuf::from("report.txt"), absolute.clone()],
        ..QuickEntryRequest::default()
    };
    let resolved = super::super::resolve_quick_entry_paths(request, directory.path()).unwrap();
    assert_eq!(
        resolved.paths,
        vec![directory.path().join("report.txt"), absolute]
    );
}

#[tokio::test]
async fn aliases_share_an_endpoint_and_distinct_data_roots_do_not() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let alias = first.path().join(".");
    assert_eq!(
        endpoint_name(first.path()).unwrap(),
        endpoint_name(&alias).unwrap()
    );
    assert_ne!(
        endpoint_name(first.path()).unwrap(),
        endpoint_name(second.path()).unwrap()
    );
}

#[tokio::test]
async fn routes_commands_to_the_open_app_and_falls_back_when_closed() {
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

    let status = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match execute_in_app(&data_dir, &words(&["status", "--json"])).await? {
                Some(status) => break Ok::<_, CliError>(status),
                None => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status["seats"], 2);
    let help = execute_pipe_in_app(&data_dir, "/help")
        .await
        .unwrap()
        .unwrap();
    assert!(
        help["answer"]
            .as_str()
            .is_some_and(|answer| answer.contains("Hull CLI slash commands"))
    );
    assert_eq!(
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .len(),
        2
    );

    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        execute_in_app(&data_dir, &words(&["status"]))
            .await
            .unwrap(),
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn routes_quick_entry_once_to_the_open_app() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().to_path_buf();
    let (runtime, _) = open_runtime(&data_dir).await.unwrap();
    let contexts = Arc::new(ProjectRuntimeContexts::new(
        Some(data_dir.clone()),
        runtime.clone(),
    ));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve_cli_with_quick_entry(
        runtime.clone(),
        contexts,
        data_dir.clone(),
        stop.clone(),
        sender,
    ));
    let request = QuickEntryRequest {
        source_app: Some("Mail".into()),
        text: Some("selected text".into()),
        paths: vec![PathBuf::from("attachment.txt")],
    };
    let client_root = data_dir.clone();
    let client_request = request.clone();
    let client = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match execute_quick_entry_in_app(&client_root, client_request.clone()).await? {
                    Some(value) => break Ok::<_, CliError>(value),
                    None => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await
        .unwrap()
    });
    let intent = tokio::time::timeout(Duration::from_secs(10), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        intent.request.paths,
        vec![std::env::current_dir().unwrap().join("attachment.txt")]
    );
    assert_eq!(intent.request.source_app, request.source_app);
    assert_eq!(intent.request.text, request.text);
    intent.confirm(true);
    let response = client.await.unwrap().unwrap();
    assert_eq!(response["queued"], true);
    assert!(receiver.try_recv().is_err());

    let rejected = tokio::spawn({
        let data_dir = data_dir.clone();
        let request = request.clone();
        async move { execute_quick_entry_in_app(&data_dir, request).await }
    });
    tokio::time::timeout(Duration::from_secs(10), receiver.recv())
        .await
        .unwrap()
        .unwrap()
        .confirm(false);
    assert!(
        rejected
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("could not show")
    );
    stop.cancel();
    server.await.unwrap().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn rejects_a_broad_pipe_and_sends_no_request_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let name = endpoint_name(directory.path()).unwrap();
    let mut options = ServerOptions::new();
    options
        .access_inbound(true)
        .access_outbound(true)
        .reject_remote_clients(true)
        .first_pipe_instance(true);
    let mut broad_server = options.create(&name).unwrap();
    let receiver = tokio::spawn(async move {
        broad_server.connect().await.unwrap();
        let mut byte = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(1), broad_server.read(&mut byte))
            .await
            .unwrap()
    });
    let error = execute_in_app(directory.path(), &words(&["status"]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("verify Hull app pipe"));
    let received = receiver.await.unwrap();
    assert!(
        matches!(received, Ok(0) | Err(_)),
        "broad pipe received request bytes"
    );
}

#[tokio::test]
async fn first_instance_collision_fails_without_replacing_the_existing_pipe() {
    let directory = tempfile::tempdir().unwrap();
    let name = endpoint_name(directory.path()).unwrap();
    let _occupied = create_server(&name, true).unwrap();
    let error = create_server(&name, true).expect_err("the second first instance must fail");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
}
