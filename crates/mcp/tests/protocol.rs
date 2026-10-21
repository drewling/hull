use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use hull_core::{
    ContentHash, EffectId, Generation, McpCall, OwnerFence, ProjectId, RunContext, RunId, Scope,
    SeatId, TaskId, Timestamp, ToolCall, ToolCallId,
};
use hull_mcp::{EffectBroker, InvocationError, McpError, McpSession, SessionKey, StdioServer};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/server.py")
}

fn python() -> Option<PathBuf> {
    let output = std::process::Command::new("python3")
        .arg("--version")
        .output()
        .ok()?;
    output.status.success().then(|| PathBuf::from("python3"))
}

fn temp_root() -> PathBuf {
    let path = std::env::temp_dir().join(format!("hull-mcp-test-{}", ProjectId::new()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn session_key(root: &Path, project: ProjectId) -> SessionKey {
    SessionKey::new(project, root, ContentHash::sha256(b"fixture-auth-profile")).unwrap()
}

fn make_call(project: ProjectId, catalog: ContentHash, schema: ContentHash) -> McpCall {
    let scope = Scope::new(project, None, None).unwrap();
    let context = RunContext::new(
        RunId::new(),
        TaskId::new(),
        scope,
        OwnerFence::new(SeatId::new(), Generation::FIRST),
        Vec::new(),
    );
    McpCall::new(
        context,
        EffectId::new(),
        ToolCall::new(
            ToolCallId::new(),
            "echo",
            json!({"text": "hello from Hull"}),
        )
        .unwrap(),
        catalog,
        schema,
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(30)),
    )
}

fn catalog_hash(schemas: &[hull_core::ToolSchema]) -> ContentHash {
    ContentHash::sha256(&serde_json::to_vec(schemas).unwrap())
}

fn authorized() -> Box<EffectBroker> {
    Box::new(|_| Box::pin(async { Ok(()) }))
}

fn denied() -> Box<EffectBroker> {
    Box::new(|_| Box::pin(async { Err(McpError::Broker("fixture denied".into())) }))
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

async fn verify_stdio_contract(
    session: &McpSession,
    project: ProjectId,
    call_log: &Path,
    schema_change: &Path,
) {
    let schemas = session.discover_tools().await.unwrap();
    assert_eq!(
        schemas.len(),
        2,
        "tools/list pagination must collect both pages"
    );
    let revision = catalog_hash(&schemas);
    let schema = tool_schema(&schemas, "echo");
    let denied_call = make_call(project, revision.clone(), schema.clone());
    assert!(matches!(
        session
            .invoke(&denied_call, &denied(), &CancellationToken::new())
            .await,
        Err(InvocationError::BeforeDispatch(McpError::Broker(_)))
    ));
    assert_eq!(
        log_lines(call_log),
        0,
        "denied broker must produce zero server calls"
    );

    let call = make_call(project, revision.clone(), schema.clone());
    let result = session
        .invoke(&call, &authorized(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.effect_id(), call.effect_id);
    assert_eq!(log_lines(call_log), 1);

    fs::write(schema_change, "changed").unwrap();
    let updated = session.discover_tools().await.unwrap();
    assert_ne!(
        catalog_hash(&updated),
        revision,
        "server schema change must change the catalog revision"
    );
    assert!(matches!(
        session
            .invoke(
                &make_call(project, revision, schema),
                &authorized(),
                &CancellationToken::new()
            )
            .await,
        Err(InvocationError::BeforeDispatch(McpError::StaleCatalog))
    ));
    assert_eq!(
        log_lines(call_log),
        1,
        "stale schema call must not reach the server"
    );

    let mut stalled_call = make_call(
        project,
        catalog_hash(&updated),
        tool_schema(&updated, "echo"),
    );
    stalled_call.call = ToolCall::new(ToolCallId::new(), "echo", json!({"text": "stall"})).unwrap();
    stalled_call.deadline =
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::milliseconds(100));
    assert!(matches!(
        session
            .invoke(&stalled_call, &authorized(), &CancellationToken::new())
            .await,
        Err(InvocationError::Uncertain { .. })
    ));
    assert_eq!(
        log_lines(call_log),
        2,
        "timed-out effects must not be replayed"
    );
    tokio::time::sleep(Duration::from_millis(550)).await;
}

#[tokio::test]
async fn real_stdio_negotiates_paginates_brokers_and_closes_child() {
    let Some(python) = python() else {
        eprintln!("SKIP: real MCP stdio test requires python3 on PATH");
        return;
    };
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("calls.jsonl");
    let schema_change = root.join("schema-change");
    let exit_marker = root.join("server-exited");
    let server = StdioServer {
        program: python,
        arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
        working_directory: root.clone(),
        environment: vec![
            (
                OsString::from("MCP_CALL_LOG"),
                call_log.clone().into_os_string(),
            ),
            (
                OsString::from("MCP_SCHEMA_CHANGE"),
                schema_change.clone().into_os_string(),
            ),
            (
                OsString::from("MCP_EXIT_MARKER"),
                exit_marker.clone().into_os_string(),
            ),
        ],
    };
    let session = McpSession::connect_stdio(
        session_key(&root, project),
        server,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    verify_stdio_contract(&session, project, &call_log, &schema_change).await;

    session.close().await.unwrap();
    wait_for_file(&exit_marker).await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn real_streamable_http_initializes_discovers_and_invokes() {
    let Some(python) = python() else {
        eprintln!("SKIP: real MCP Streamable HTTP test requires python3 on PATH");
        return;
    };
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("http-calls.jsonl");
    let mut server = Command::new(python)
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", &call_log)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = server.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let ready = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let port: u16 = ready.strip_prefix("READY ").unwrap().parse().unwrap();

    let session = McpSession::connect_http(
        session_key(&root, project),
        format!("http://127.0.0.1:{port}/mcp"),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let schemas = session.discover_tools().await.unwrap();
    assert_eq!(
        schemas.len(),
        2,
        "HTTP tools/list pagination must collect both pages"
    );
    let call = make_call(
        project,
        catalog_hash(&schemas),
        tool_schema(&schemas, "echo"),
    );
    let result = session
        .invoke(&call, &authorized(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.effect_id(), call.effect_id);
    assert_eq!(log_lines(&call_log), 1);

    session.close().await.unwrap();
    server.kill().await.unwrap();
    let _ = server.wait().await;
    fs::remove_dir_all(root).unwrap();
}
