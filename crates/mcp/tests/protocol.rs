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

fn temp_root() -> PathBuf {
    let path = std::env::temp_dir().join(format!("hull-mcp-test-{}", ProjectId::new()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn session_key(project: ProjectId) -> SessionKey {
    SessionKey::new(project, "fixture", ContentHash::sha256(b"fixture-revision"))
}

fn make_call(project: ProjectId, catalog: ContentHash, schema: ContentHash, text: &str) -> McpCall {
    let scope = Scope::new(project, None, None).unwrap();
    let context = RunContext::new(
        RunId::new(),
        TaskId::new(),
        scope,
        SeatId::new(),
        Vec::new(),
    );
    McpCall::new(
        context,
        ToolCall::new(ToolCallId::new(), "echo", json!({ "text": text })).unwrap(),
        catalog,
        schema,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(30)),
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

async fn wait_for_file(path: &Path) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("server process did not exit after session close");
}

#[tokio::test]
async fn stdio_connects_and_invokes_one_tool() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("calls.jsonl");
    let exit_marker = root.join("server-exited");
    let server = StdioServer {
        program: PathBuf::from("python3"),
        arguments: vec![fixture().into_os_string(), "stdio".into()],
        working_directory: root.clone(),
        environment: vec![
            ("MCP_CALL_LOG".into(), call_log.clone().into_os_string()),
            (
                "MCP_EXIT_MARKER".into(),
                exit_marker.clone().into_os_string(),
            ),
        ],
    };
    let session = McpSession::connect_stdio(
        session_key(project),
        server,
        std::env::vars_os().collect(),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let catalog = session.discover_tools().await.unwrap();
    assert_eq!(catalog.tools.len(), 1);
    let schema = tool_schema(&catalog.tools, "echo");
    let call = make_call(project, catalog.revision, schema, "hello from Hull");
    let result = session
        .invoke_with_dispatch_hook(&call, &CancellationToken::new(), || ())
        .await
        .unwrap();
    assert!(matches!(
        result.outcome(),
        hull_core::ToolOutcome::Success { .. }
    ));
    assert_eq!(log_lines(&call_log), 1);

    session.close().await.unwrap();
    wait_for_file(&exit_marker).await;
    fs::remove_dir_all(root).unwrap();
}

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
        vec![("PATH".into(), bin.into_os_string())],
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(session.discover_tools().await.unwrap().tools.len(), 1);
}

#[tokio::test]
async fn expired_http_session_fails_the_call_without_reinitializing_or_replaying_it() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: python3 not found on PATH");
        return;
    }
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let root = temp_root();
    let initialize_log = root.join("initialize.log");
    let mut child = tokio::process::Command::new("python3")
        .arg(fixture())
        .arg("http")
        .env("MCP_LIFECYCLE", "initialize")
        .env("MCP_INIT_LOG", &initialize_log)
        .env("MCP_EXPIRE_ON_CALL", "1")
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
    let port: u16 = ready.strip_prefix("READY ").unwrap().parse().unwrap();
    let endpoint = format!("http://127.0.0.1:{port}/mcp");
    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        endpoint,
        hull_mcp::HttpHeaders::default(),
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

    assert!(outcome.is_err());
    assert_eq!(log_lines(&initialize_log), 1);
}

#[tokio::test]
async fn two_calls_to_a_slow_tool_run_at_the_same_time() {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let root = temp_root();
    let mut child = tokio::process::Command::new("python3")
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", root.join("calls.jsonl"))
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
    let port: u16 = ready.strip_prefix("READY ").unwrap().parse().unwrap();
    let project = ProjectId::new();
    let session = McpSession::connect_http(
        session_key(project),
        format!("http://127.0.0.1:{port}/mcp"),
        hull_mcp::HttpHeaders::default(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let catalog = session.discover_tools().await.unwrap();
    let schema = tool_schema(&catalog.tools, "echo");
    let call = make_call(project, catalog.revision, schema, "stall");
    let never = CancellationToken::new();

    let started = std::time::Instant::now();
    let (first, second) = tokio::join!(
        session.invoke_with_dispatch_hook(&call, &never, || ()),
        session.invoke_with_dispatch_hook(&call, &never, || ()),
    );

    first.unwrap();
    second.unwrap();
    // The fixture stalls each call for 0.5s, so serial calls would take a full second.
    assert!(started.elapsed() < Duration::from_millis(900));
}
