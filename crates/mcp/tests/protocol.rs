use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use hull_core::{
    ContentHash, EffectId, Generation, McpCall, OwnerFence, ProjectId, RunContext, RunId, Scope,
    SeatId, TaskId, Timestamp, ToolCall, ToolCallId,
};
use hull_mcp::{
    EffectBroker, InvocationError, McpError, McpSession, SessionKey, StdioServer, TransportIdentity,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

static PROTOCOL_FIXTURE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/server.py")
}

fn temp_root() -> PathBuf {
    let path = std::env::temp_dir().join(format!("hull-mcp-test-{}", ProjectId::new()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn session_key(root: &Path, project: ProjectId, endpoint: TransportIdentity) -> SessionKey {
    SessionKey::new(
        project,
        root,
        endpoint,
        ContentHash::sha256(b"fixture-credential-reference"),
        ContentHash::sha256(b"fixture-credential-revision"),
        ContentHash::sha256(b"fixture-authorization-context"),
    )
    .unwrap()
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

fn authorized() -> Box<EffectBroker> {
    Box::new(|_| Box::pin(async { Ok(()) }))
}

fn denied() -> Box<EffectBroker> {
    Box::new(|_| Box::pin(async { Err(McpError::Broker("fixture denied".into())) }))
}

fn catalog_hash(schemas: &[hull_core::ToolSchema]) -> ContentHash {
    ContentHash::sha256(&serde_json::to_vec(schemas).unwrap())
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

#[cfg_attr(not(has_python3), ignore = "requires python3 on PATH")]
#[tokio::test]
async fn stdio_connects_and_invokes_one_tool() {
    let _fixture_lock = PROTOCOL_FIXTURE_LOCK.lock().await;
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
    let endpoint = TransportIdentity::stdio(&server);
    let session = McpSession::connect_stdio(
        session_key(&root, project, endpoint),
        server,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(session.negotiated_protocol_version(), "2026-07-28");
    let schemas = session.discover_tools().await.unwrap();
    assert_eq!(schemas.len(), 1);
    let catalog = catalog_hash(&schemas);
    let schema = tool_schema(&schemas, "echo");
    let denied_call = make_call(project, catalog.clone(), schema.clone());
    assert!(matches!(
        session
            .invoke(&denied_call, &denied(), &CancellationToken::new())
            .await,
        Err(InvocationError::BeforeDispatch(McpError::Broker(_)))
    ));
    assert_eq!(log_lines(&call_log), 0);

    let call = make_call(project, catalog, schema);
    let result = session
        .invoke(&call, &authorized(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.effect_id(), Some(call.effect_id));
    assert_eq!(log_lines(&call_log), 1);

    session.close().await.unwrap();
    wait_for_file(&exit_marker).await;
    fs::remove_dir_all(root).unwrap();
}
