#![cfg(test)]

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use hull_core::{
    ContentHash, McpCall, ProjectId, RunContext, RunId, Scope, SeatId, TaskId, Timestamp, ToolCall,
    ToolCallId,
};
use hull_mcp::{McpSession, SessionKey, StdioServer};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/server.py")
}

fn python_available() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok()
}

fn temp_root() -> PathBuf {
    let path = std::env::temp_dir().join(format!("hull-mcp-test-{}", ProjectId::new()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn session_key(project: ProjectId) -> SessionKey {
    SessionKey::new(project, "fixture", ContentHash::sha256(b"fixture-revision"))
}

fn make_call(project: ProjectId, catalog: ContentHash, schema: ContentHash, text: &str) -> McpCall {
    let scope = Scope::of_project(project);
    let context = RunContext {
        run: RunId::new(),
        owner: SeatId::new(),
        target: hull_core::RunTarget::Project {
            project: scope.project(),
            task: TaskId::new(),
        },
    };
    McpCall::new(
        context,
        ToolCall::new(ToolCallId::new(), "echo", json!({ "text": text })).unwrap(),
        catalog,
        schema,
        Timestamp::from_utc(Timestamp::now().as_utc() + Duration::from_secs(30)).unwrap(),
    )
}

fn tool_schema(schemas: &[hull_core::ToolSchema], name: &str) -> ContentHash {
    schemas
        .iter()
        .find(|schema| schema.name == name)
        .unwrap()
        .schema_hash
        .clone()
}

fn log_lines(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .count()
}

async fn start_http_fixture(
    environment: &[(&str, &std::ffi::OsStr)],
) -> (tokio::process::Child, u16) {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut command = tokio::process::Command::new("python3");
    command.arg(fixture()).arg("http");
    for (name, value) in environment {
        command.env(name, value);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = tokio::time::timeout(Duration::from_secs(60), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let port = ready.strip_prefix("READY ").unwrap().parse().unwrap();
    (child, port)
}

#[tokio::test]
async fn stop_ends_only_the_dispatched_runs_worker() {
    if !python_available() {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let server = StdioServer {
        program: PathBuf::from("python3"),
        arguments: vec![fixture().into_os_string(), "stdio".into()],
        working_directory: root.path().to_owned(),
        environment: vec![(
            "MCP_CALL_LOG".into(),
            root.path().join("calls.jsonl").into_os_string(),
        )],
    };
    let environment = std::env::vars_os().collect::<Vec<_>>();
    let connect = |worker, stop| {
        McpSession::connect_stdio(
            session_key(project),
            server.clone(),
            &environment,
            worker,
            stop,
        )
    };
    let catalog = connect(Some(server.clone()), CancellationToken::new())
        .await
        .unwrap();
    let tools = catalog.discover_tools().await.unwrap();
    let call = make_call(
        project,
        tools.revision,
        tool_schema(&tools.tools, "echo"),
        "hello",
    );
    let stop = CancellationToken::new();
    let other_stop = CancellationToken::new();
    let first = connect(None, stop.clone()).await.unwrap();
    let second = connect(None, other_stop.clone()).await.unwrap();
    first.discover_tools().await.unwrap();
    second.discover_tools().await.unwrap();

    let cancel = CancellationToken::new();
    catalog
        .invoke_on(&first, &call, &cancel, || cancel.cancel())
        .await
        .unwrap_err();
    tokio::time::timeout(Duration::from_secs(1), first.stopped())
        .await
        .unwrap();
    catalog
        .invoke_on(&second, &call, &CancellationToken::new(), || ())
        .await
        .unwrap();
    assert_eq!(log_lines(&root.path().join("calls.jsonl")), 1);
    catalog.retire().unwrap();
    catalog
        .invoke_on(&second, &call, &CancellationToken::new(), || ())
        .await
        .unwrap_err();
    assert_eq!(log_lines(&root.path().join("calls.jsonl")), 1);
}

#[tokio::test]
async fn stdio_discovery_does_not_clear_a_failed_call_but_a_successful_call_does() {
    if !python_available() {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("calls.jsonl");
    let exit_marker = root.join("server-exited");
    let exit_path = exit_marker.as_os_str().to_owned();
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_notification.local_addr().unwrap().to_string();
    let server = StdioServer {
        program: PathBuf::from("python3"),
        arguments: vec![fixture().into_os_string(), "stdio".into()],
        working_directory: root.clone(),
        environment: vec![
            ("MCP_CALL_LOG".into(), call_log.clone().into_os_string()),
            ("MCP_EXIT_MARKER".into(), exit_path),
            ("MCP_EXIT_NOTIFY".into(), exit_address.into()),
        ],
    };
    let session = McpSession::connect_stdio(
        session_key(project),
        server,
        &std::env::vars_os().collect::<Vec<_>>(),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        session.instructions(),
        Some("Pass a session label on every call.")
    );

    let catalog = session.discover_tools().await.unwrap();
    assert_eq!(catalog.tools.len(), 1);
    let schema = tool_schema(&catalog.tools, "echo");
    let failed = make_call(
        project,
        catalog.revision.clone(),
        schema.clone(),
        "fixture error",
    );
    let mut slow = make_call(project, catalog.revision.clone(), schema.clone(), "stall");
    let call = make_call(project, catalog.revision, schema, "hello from Hull");
    let mut expired = call.clone();
    expired.deadline =
        Timestamp::from_utc(Timestamp::now().as_utc() - Duration::from_secs(1)).unwrap();
    let error = session
        .invoke_with_dispatch_hook(&expired, &CancellationToken::new(), || ())
        .await
        .unwrap_err();
    assert!(matches!(error, hull_mcp::McpError::Caused { context, .. }
        if matches!(*context, hull_mcp::McpError::DeadlineBeforeDispatch)));
    assert_eq!(log_lines(&call_log), 0);
    assert_eq!(
        session.last_call_outcome(),
        hull_mcp::McpCallOutcome::Unknown
    );
    let (failure, _) = session
        .invoke_with_dispatch_hook(&failed, &CancellationToken::new(), || ())
        .await
        .unwrap();
    assert!(matches!(
        failure.outcome(),
        hull_core::ToolOutcome::Error { .. }
    ));
    session.discover_tools().await.unwrap();
    assert_eq!(
        session.last_call_outcome(),
        hull_mcp::McpCallOutcome::Failed
    );
    assert_eq!(log_lines(&call_log), 1);
    let (result, images) = session
        .invoke_with_dispatch_hook(&call, &CancellationToken::new(), || ())
        .await
        .unwrap();
    // Images come back as bytes for the runtime to store.
    assert_eq!(
        images,
        vec![("image/png".to_string(), b"\x89PNG\r\n".to_vec())]
    );
    // Structured fields reach the model once; the echoed text is not repeated.
    assert_eq!(
        result.outcome(),
        &hull_core::ToolOutcome::Success {
            content: vec![
                hull_core::ContentBlock::Text {
                    text: "hello from Hull".into()
                },
                hull_core::ContentBlock::Text {
                    text: r#"{"capture_id":"capture-1"}"#.into()
                },
            ]
        }
    );
    assert_eq!(log_lines(&call_log), 2);
    assert_eq!(
        session.last_call_outcome(),
        hull_mcp::McpCallOutcome::Succeeded
    );

    slow.deadline =
        Timestamp::from_utc(Timestamp::now().as_utc() + Duration::from_millis(150)).unwrap();
    let error = session
        .invoke_with_dispatch_hook(&slow, &CancellationToken::new(), || ())
        .await
        .unwrap_err();
    assert_eq!(error.cause(), Some(hull_mcp::FailureCause::TimedOut));
    assert!(error.to_string().contains("Hull's MCP call deadline"));

    let cancelled = CancellationToken::new();
    session
        .invoke_with_dispatch_hook(&call, &cancelled, || cancelled.cancel())
        .await
        .unwrap_err();
    assert_eq!(
        session.last_call_outcome(),
        hull_mcp::McpCallOutcome::Failed
    );

    // The reread after a list change counts against the call, so a server that never answers
    // it cannot hold the call, and nothing is sent.
    let mut change = call.clone();
    change.call =
        ToolCall::new(ToolCallId::new(), "echo", json!({"text": "change tools"})).unwrap();
    session
        .invoke_with_dispatch_hook(&change, &CancellationToken::new(), || ())
        .await
        .unwrap();
    let logged = log_lines(&call_log);
    let mut unread = call.clone();
    for _ in 0..2 {
        unread.deadline =
            Timestamp::from_utc(Timestamp::now().as_utc() + Duration::from_millis(150)).unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(10),
            session.invoke_with_dispatch_hook(&unread, &CancellationToken::new(), || ()),
        )
        .await
        .expect("the reread must end with the call's deadline")
        .unwrap_err();
        assert!(matches!(error, hull_mcp::McpError::DeadlineBeforeDispatch));
    }
    assert_eq!(log_lines(&call_log), logged);

    session.close().await.unwrap();
    session.close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), exit_notification.accept())
        .await
        .expect("server did not signal fixture shutdown")
        .expect("could not accept fixture shutdown signal");
    assert!(exit_marker.exists(), "missing shutdown marker");
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn close_reports_timeout_when_server_cleanup_is_still_blocked() {
    use tokio::io::AsyncWriteExt;

    if !python_available() {
        return;
    }
    let root = temp_root();
    let exit_notification = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = StdioServer {
        program: PathBuf::from("python3"),
        arguments: vec![fixture().into_os_string(), "stdio".into()],
        working_directory: root.clone(),
        environment: vec![
            (
                "MCP_EXIT_MARKER".into(),
                root.join("exited").into_os_string(),
            ),
            (
                "MCP_EXIT_NOTIFY".into(),
                exit_notification.local_addr().unwrap().to_string().into(),
            ),
            ("MCP_EXIT_GATE".into(), "1".into()),
        ],
    };
    let session = McpSession::connect_stdio(
        session_key(ProjectId::new()),
        server,
        &std::env::vars_os().collect::<Vec<_>>(),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let close = session.close();
    tokio::pin!(close);
    let mut gate = tokio::select! {
        result = &mut close => panic!("close returned before cleanup started: {result:?}"),
        accepted = tokio::time::timeout(Duration::from_secs(60), exit_notification.accept()) => {
            accepted.unwrap().unwrap().0
        }
    };
    let result = close.await;
    let retry = session.close().await;
    gate.write_all(b"1").await.unwrap();
    assert!(
        matches!(result, Err(hull_mcp::McpError::Connection(message)) if message == "MCP close timed out")
    );
    assert!(
        matches!(retry, Err(hull_mcp::McpError::Connection(message)) if message == "MCP close did not complete")
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_server_is_found_by_bare_name_through_the_inherited_path() {
    use std::os::unix::fs::PermissionsExt;

    let Ok(python) = std::process::Command::new("sh")
        .args(["-c", "command -v python3"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    else {
        return;
    };
    if python.is_empty() {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = temp_root();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let launcher = bin.join("hull-bare-name-server");
    fs::write(&launcher, format!("#!/bin/sh\nexec {python} \"$@\"\n")).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let project = ProjectId::new();
    let server = StdioServer {
        program: PathBuf::from("hull-bare-name-server"),
        arguments: vec![fixture().into_os_string(), "stdio".into()],
        working_directory: root.clone(),
        environment: Vec::new(),
    };
    let session = McpSession::connect_stdio(
        session_key(project),
        server,
        &[("PATH".into(), bin.into_os_string())],
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(session.discover_tools().await.unwrap().tools.len(), 1);
}

#[tokio::test]
async fn expired_http_session_fails_the_call_without_reinitializing_or_replaying_it() {
    if !python_available() {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = temp_root();
    let initialize_log = root.join("initialize.log");
    let (_child, port) = start_http_fixture(&[
        ("MCP_LIFECYCLE", "initialize".as_ref()),
        ("MCP_INIT_LOG", initialize_log.as_os_str()),
        ("MCP_EXPIRE_ON_CALL", root.join("expired").as_os_str()),
    ])
    .await;
    let endpoint = format!("http://127.0.0.1:{port}/mcp");
    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        endpoint,
        hull_mcp::HttpHeaders::default(),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let catalog = session.discover_tools().await.unwrap();
    let schema = tool_schema(&catalog.tools, "echo");

    let call = make_call(project, catalog.revision, schema, "hello from Hull");
    let outcome = session
        .invoke_with_dispatch_hook(&call, &CancellationToken::new(), || ())
        .await;

    let error = outcome.unwrap_err();
    assert_eq!(error.cause(), Some(hull_mcp::FailureCause::SessionExpired));
    assert!(session.is_lost(), "the dead session is not reused");
    assert_eq!(log_lines(&initialize_log), 1);
}

#[tokio::test]
async fn two_calls_to_a_slow_tool_run_at_the_same_time() {
    let root = temp_root();
    let call_log = root.join("calls.jsonl");
    let (_child, port) = start_http_fixture(&[("MCP_CALL_LOG", call_log.as_os_str())]).await;
    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        format!("http://127.0.0.1:{port}/mcp"),
        hull_mcp::HttpHeaders::default(),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let catalog = session.discover_tools().await.unwrap();
    let schema = tool_schema(&catalog.tools, "echo");
    let call = make_call(project, catalog.revision, schema, "rendezvous");
    let never = CancellationToken::new();

    // The fixture answers neither call until both have arrived, so serial calls would hang.
    let (first, second) = tokio::join!(
        session.invoke_with_dispatch_hook(&call, &never, || ()),
        session.invoke_with_dispatch_hook(&call, &never, || ()),
    );

    first.unwrap();
    second.unwrap();
}

#[tokio::test]
async fn a_401_from_the_server_is_reported_as_needing_sign_in() {
    if !python_available() {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = temp_root();
    let auth_log = root.join("auth.log");
    let (_child, port) = start_http_fixture(&[
        ("MCP_EXPECT_BEARER", "secret".as_ref()),
        ("MCP_AUTH_LOG", auth_log.as_os_str()),
    ])
    .await;

    let result = McpSession::connect_http(
        session_key(ProjectId::new()),
        format!("http://127.0.0.1:{port}/mcp"),
        hull_mcp::HttpHeaders::default(),
        Some(&root.join("auth")),
        CancellationToken::new(),
    )
    .await;

    assert!(
        matches!(result, Err(hull_mcp::McpError::Caused { context, .. }) if matches!(*context, hull_mcp::McpError::SignInNeeded))
    );
}

/// Connects over HTTP with the given headers, discovers tools and makes one call.
async fn discover_and_call(
    port: u16,
    path: &str,
    headers: hull_mcp::HttpHeaders,
    call_log: &Path,
) -> serde_json::Value {
    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        format!("http://127.0.0.1:{port}{path}"),
        headers,
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let catalog = session.discover_tools().await.unwrap();
    let schema = tool_schema(&catalog.tools, "echo");
    let call = make_call(project, catalog.revision, schema, "hello");
    session
        .invoke_with_dispatch_hook(&call, &CancellationToken::new(), || ())
        .await
        .unwrap();
    let logged = fs::read_to_string(call_log).unwrap();
    serde_json::from_str(logged.lines().next().unwrap()).unwrap()
}

#[tokio::test]
async fn http_servers_of_both_handshakes_accept_a_bearer_header() {
    for lifecycle in ["modern", "initialize"] {
        let root = temp_root();
        let call_log = root.join("calls.jsonl");
        let auth_log = root.join("auth.log");
        let (_child, port) = start_http_fixture(&[
            ("MCP_LIFECYCLE", lifecycle.as_ref()),
            ("MCP_CALL_LOG", call_log.as_os_str()),
            ("MCP_EXPECT_BEARER", "secret".as_ref()),
            ("MCP_AUTH_LOG", auth_log.as_os_str()),
        ])
        .await;
        let headers =
            hull_mcp::HttpHeaders::new([("Authorization".into(), "Bearer secret".into())]).unwrap();

        let call = discover_and_call(port, "/mcp", headers, &call_log).await;

        assert_eq!(call["arguments"]["text"], "hello", "{lifecycle}");
        assert!(!fs::read_to_string(&auth_log).unwrap().contains("denied"));
    }
}

#[tokio::test]
async fn a_legacy_http_sse_server_is_discovered_and_called() {
    let root = temp_root();
    let call_log = root.join("calls.jsonl");
    let auth_log = root.join("auth.log");
    let (_child, port) = start_http_fixture(&[
        ("MCP_EXPECT_BEARER", "fixture".as_ref()),
        ("MCP_AUTH_LOG", auth_log.as_os_str()),
        ("MCP_TRANSPORT", "sse".as_ref()),
        ("MCP_LIFECYCLE", "initialize".as_ref()),
        ("MCP_CALL_LOG", call_log.as_os_str()),
        // Legacy servers reject the Streamable HTTP POST with any 4xx, not only 405.
        ("MCP_LEGACY_POST_STATUS", "404".as_ref()),
    ])
    .await;

    let unsigned = McpSession::connect_http(
        session_key(ProjectId::new()),
        format!("http://127.0.0.1:{port}/sse"),
        hull_mcp::HttpHeaders::default(),
        None,
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(unsigned, Err(error) if error.needs_sign_in()));
    let headers =
        hull_mcp::HttpHeaders::new([("Authorization".into(), "Bearer fixture".into())]).unwrap();
    let call = discover_and_call(port, "/sse", headers, &call_log).await;

    assert_eq!(call["arguments"]["text"], "hello");
}

#[tokio::test]
async fn http_connection_error_does_not_probe_legacy_sse() {
    let root = temp_root();
    let requests = root.join("requests.log");
    let (_child, port) = start_http_fixture(&[
        ("MCP_REFUSE_POST", "503".as_ref()),
        ("MCP_REQUEST_LOG", requests.as_os_str()),
    ])
    .await;

    let error = McpSession::connect_http(
        session_key(ProjectId::new()),
        format!("http://127.0.0.1:{port}/mcp"),
        hull_mcp::HttpHeaders::default(),
        None,
        CancellationToken::new(),
    )
    .await
    .err()
    .expect("the server rejected the connection");

    assert_eq!(
        error.cause(),
        Some(hull_mcp::FailureCause::HttpStatus(
            http::StatusCode::SERVICE_UNAVAILABLE.as_u16()
        ))
    );
    assert_eq!(
        fs::read_to_string(requests)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["POST"]
    );
}

/// Opens `url` the way a browser would: follows the authorization server's redirect back to
/// Hull's loopback callback.
fn browse(url: &str) -> std::io::Result<bool> {
    use std::io::{Read, Write};
    let mut url = url.to_owned();
    for _ in 0..2 {
        let rest = url.strip_prefix("http://").unwrap().to_owned();
        let (host, path) = rest.split_once('/').unwrap();
        let mut stream = std::net::TcpStream::connect(host)?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        match reply
            .lines()
            .find_map(|line| line.strip_prefix("Location: "))
        {
            Some(location) => url = location.to_owned(),
            None => break,
        }
    }
    Ok(true)
}

/// Signs in to a fixture authorization server, then connects with the saved tokens and calls a tool.
/// Returns what the authorization server saw, one JSON entry per line.
async fn sign_in_and_call(oauth: &[(&str, &str)]) -> Vec<serde_json::Value> {
    let root = temp_root();
    let (oauth_log, call_log) = (root.join("oauth.log"), root.join("calls.jsonl"));
    let auth_log = root.join("auth.log");
    let mut environment = vec![
        ("MCP_OAUTH_LOG", oauth_log.as_os_str()),
        ("MCP_CALL_LOG", call_log.as_os_str()),
        ("MCP_AUTH_LOG", auth_log.as_os_str()),
        ("MCP_EXPECT_BEARER", "access-token".as_ref()),
    ];
    environment.extend(oauth.iter().map(|(name, value)| (*name, value.as_ref())));
    let (_child, port) = start_http_fixture(&environment).await;
    let endpoint = format!("http://127.0.0.1:{port}/mcp");
    let auth = root.join("auth");

    hull_mcp::sign_in(&endpoint, &auth, browse_in_background)
        .await
        .unwrap();

    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        endpoint,
        hull_mcp::HttpHeaders::default(),
        Some(&auth),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let catalog = session.discover_tools().await.unwrap();
    let schema = tool_schema(&catalog.tools, "echo");
    let call = make_call(project, catalog.revision, schema, "signed in");
    session
        .invoke_with_dispatch_hook(&call, &CancellationToken::new(), || ())
        .await
        .unwrap();
    assert_eq!(log_lines(&call_log), 1);
    fs::read_to_string(oauth_log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn browse_in_background(url: &str) -> std::io::Result<bool> {
    let url = url.to_owned();
    std::thread::spawn(move || browse(&url));
    Ok(true)
}

#[tokio::test]
async fn a_client_id_metadata_document_identifies_hull_when_the_server_accepts_one() {
    let seen = sign_in_and_call(&[("MCP_OAUTH_CIMD", "1")]).await;

    assert_eq!(
        seen[0]["authorize"]["client_id"],
        "https://drewling.github.io/hull/oauth/client.json"
    );
}

#[tokio::test]
async fn hull_registers_dynamically_when_the_server_offers_no_other_way() {
    let seen = sign_in_and_call(&[("MCP_OAUTH_REGISTRATION", "1")]).await;

    assert_eq!(seen[0]["register"], "Hull");
    assert_eq!(seen[1]["authorize"]["client_id"], "registered-client");
}
