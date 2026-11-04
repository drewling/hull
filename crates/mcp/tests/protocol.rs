use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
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
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

static PROTOCOL_FIXTURE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/server.py")
}

fn python() -> PathBuf {
    PathBuf::from("python3")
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

struct DispatchEnd(Arc<AtomicUsize>);

impl Drop for DispatchEnd {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

async fn assert_cancel_during_broker_is_uncertain(
    session: &McpSession,
    project: ProjectId,
    revision: ContentHash,
    schema: ContentHash,
    call_log: &Path,
) {
    let cancellation = CancellationToken::new();
    let broker_entered = std::sync::Arc::new(tokio::sync::Notify::new());
    let release_broker = std::sync::Arc::new(tokio::sync::Notify::new());
    let broker_committed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let broker: Box<EffectBroker> = {
        let broker_entered = broker_entered.clone();
        let release_broker = release_broker.clone();
        let broker_committed = broker_committed.clone();
        Box::new(move |_| {
            let broker_entered = broker_entered.clone();
            let release_broker = release_broker.clone();
            let broker_committed = broker_committed.clone();
            Box::pin(async move {
                broker_committed.store(true, std::sync::atomic::Ordering::SeqCst);
                broker_entered.notify_one();
                release_broker.notified().await;
                Ok(())
            })
        })
    };
    let race_call = make_call(project, revision, schema);
    let cancel_during_broker = {
        let cancellation = cancellation.clone();
        async move {
            broker_entered.notified().await;
            cancellation.cancel();
            release_broker.notify_one();
        }
    };
    let (race_result, ()) = tokio::join!(
        session.invoke(&race_call, broker.as_ref(), &cancellation),
        cancel_during_broker
    );
    assert!(matches!(
        race_result,
        Err(InvocationError::Uncertain { effect_id, .. }) if effect_id == race_call.effect_id
    ));
    assert!(broker_committed.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        log_lines(call_log),
        0,
        "cancellation after broker commit must not dispatch remotely"
    );
}

async fn verify_http_contract(
    session: &McpSession,
    project: ProjectId,
    call_log: &Path,
    schema_change: &Path,
    auth_log: &Path,
    stalled_response_marker: &Path,
) -> Vec<hull_core::ToolSchema> {
    let schemas = session.discover_tools().await.unwrap();
    assert_eq!(schemas.len(), 2, "HTTP tools/list must collect both pages");
    let revision = catalog_hash(&schemas);
    let schema = tool_schema(&schemas, "echo");
    let denied_call = make_call(project, revision.clone(), schema.clone());
    let denied_dispatches = Arc::new(AtomicUsize::new(0));
    let denied_dispatches_for_hook = denied_dispatches.clone();
    assert!(matches!(
        session
            .invoke_with_dispatch_hook(
                &denied_call,
                &denied(),
                &CancellationToken::new(),
                move || denied_dispatches_for_hook.fetch_add(1, Ordering::SeqCst),
            )
            .await,
        Err(InvocationError::BeforeDispatch(McpError::Broker(_)))
    ));
    assert_eq!(denied_dispatches.load(Ordering::SeqCst), 0);
    assert_eq!(log_lines(call_log), 0, "denial must prevent HTTP dispatch");

    let call = make_call(project, revision.clone(), schema);
    let successful_dispatches = Arc::new(AtomicUsize::new(0));
    let successful_dispatches_for_hook = successful_dispatches.clone();
    let result = session
        .invoke_with_dispatch_hook(&call, &authorized(), &CancellationToken::new(), move || {
            successful_dispatches_for_hook.fetch_add(1, Ordering::SeqCst)
        })
        .await
        .unwrap();
    assert_eq!(successful_dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(result.effect_id(), Some(call.effect_id));
    assert_eq!(log_lines(call_log), 1);
    let auth_entries = fs::read_to_string(auth_log).unwrap();
    assert!(
        !auth_entries.trim().is_empty(),
        "bearer auth must reach the HTTP fixture"
    );
    assert!(auth_entries.lines().all(|line| line == "authorized"));

    fs::write(schema_change, "changed").unwrap();
    let updated = session.discover_tools().await.unwrap();
    assert_ne!(catalog_hash(&updated), revision);
    assert!(matches!(
        session
            .invoke(
                &make_call(project, revision, tool_schema(&schemas, "echo")),
                &authorized(),
                &CancellationToken::new(),
            )
            .await,
        Err(InvocationError::BeforeDispatch(McpError::StaleCatalog))
    ));
    assert_eq!(
        log_lines(call_log),
        1,
        "stale HTTP schema must not dispatch"
    );

    let mut stalled_call = make_call(
        project,
        catalog_hash(&updated),
        tool_schema(&updated, "echo"),
    );
    stalled_call.call = ToolCall::new(ToolCallId::new(), "echo", json!({"text": "stall"})).unwrap();
    stalled_call.deadline =
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::milliseconds(100));
    let stalled_dispatches = Arc::new(AtomicUsize::new(0));
    let stalled_dispatches_for_hook = stalled_dispatches.clone();
    let stalled_guard_drops = Arc::new(AtomicUsize::new(0));
    let stalled_guard_drops_for_hook = stalled_guard_drops.clone();
    assert!(matches!(
        session
            .invoke_with_dispatch_hook(
                &stalled_call,
                &authorized(),
                &CancellationToken::new(),
                move || {
                    stalled_dispatches_for_hook.fetch_add(1, Ordering::SeqCst);
                    DispatchEnd(stalled_guard_drops_for_hook)
                },
            )
            .await,
        Err(InvocationError::Uncertain { effect_id, .. }) if effect_id == stalled_call.effect_id
    ));
    assert_eq!(stalled_dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(stalled_guard_drops.load(Ordering::SeqCst), 1);
    assert_eq!(
        log_lines(call_log),
        2,
        "timed-out HTTP effects must not be replayed"
    );
    let response_attempt = wait_for_stalled_response_attempt(stalled_response_marker).await;
    assert!(
        matches!(
            response_attempt.as_str(),
            "write_returned" | "write_raised" | "send_raised"
        ),
        "HTTP fixture should finish its delayed response send attempt, got {response_attempt:?}"
    );
    updated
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

async fn wait_for_stalled_response_attempt(path: &Path) -> String {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(outcome) = fs::read_to_string(path)
                && !outcome.is_empty()
            {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture did not finish attempting the delayed response after the client deadline")
}

async fn verify_stdio_contract(
    session: &McpSession,
    project: ProjectId,
    call_log: &Path,
    schema_change: &Path,
    stalled_response_marker: &Path,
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

    assert_cancel_during_broker_is_uncertain(
        session,
        project,
        revision.clone(),
        schema.clone(),
        call_log,
    )
    .await;

    let call = make_call(project, revision.clone(), schema.clone());
    let result = session
        .invoke(&call, &authorized(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.effect_id(), Some(call.effect_id));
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
    assert_eq!(
        wait_for_stalled_response_attempt(stalled_response_marker).await,
        "write_returned",
        "stdio fixture should finish writing the delayed response"
    );
}

#[cfg_attr(not(has_python3), ignore = "requires python3 on PATH")]
#[tokio::test]
async fn real_stdio_negotiates_paginates_brokers_and_closes_child() {
    let _fixture_lock = PROTOCOL_FIXTURE_LOCK.lock().await;
    let python = python();
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("calls.jsonl");
    let schema_change = root.join("schema-change");
    let exit_marker = root.join("server-exited");
    let stalled_response_marker = root.join("stalled-response-attempt");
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
            (
                OsString::from("MCP_STALL_RESPONSE_ATTEMPT"),
                stalled_response_marker.clone().into_os_string(),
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

    verify_stdio_contract(
        &session,
        project,
        &call_log,
        &schema_change,
        &stalled_response_marker,
    )
    .await;

    session.close().await.unwrap();
    wait_for_file(&exit_marker).await;
    fs::remove_dir_all(root).unwrap();
}

#[cfg_attr(not(has_python3), ignore = "requires python3 on PATH")]
#[tokio::test]
async fn real_streamable_http_initializes_discovers_and_invokes() {
    let _fixture_lock = PROTOCOL_FIXTURE_LOCK.lock().await;
    let python = python();
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("http-calls.jsonl");
    let schema_change = root.join("http-schema-change");
    let auth_log = root.join("http-auth.jsonl");
    let stalled_response_marker = root.join("http-stalled-response-attempt");
    let bearer_token = "hull-fixture-token";
    let mut server = Command::new(python)
        .arg(fixture())
        .arg("http")
        .env("MCP_CALL_LOG", &call_log)
        .env("MCP_SCHEMA_CHANGE", &schema_change)
        .env("MCP_STALL_RESPONSE_ATTEMPT", &stalled_response_marker)
        .env("MCP_EXPECT_BEARER", bearer_token)
        .env("MCP_AUTH_LOG", &auth_log)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = server.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let ready = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .expect("HTTP fixture did not announce readiness within 10 seconds")
        .expect("failed to read HTTP fixture readiness")
        .expect("HTTP fixture exited before announcing readiness");
    let port: u16 = ready.strip_prefix("READY ").unwrap().parse().unwrap();

    let endpoint = format!("http://127.0.0.1:{port}/mcp?token=never-log-this-url-token");
    let session = McpSession::connect_http(
        session_key(
            &root,
            project,
            TransportIdentity::streamable_http(&endpoint),
        ),
        endpoint,
        Some(bearer_token.into()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(session.negotiated_protocol_version(), "2026-07-28");
    let updated = verify_http_contract(
        &session,
        project,
        &call_log,
        &schema_change,
        &auth_log,
        &stalled_response_marker,
    )
    .await;

    server.kill().await.unwrap();
    let _ = server.wait().await;
    let failed_call = make_call(
        project,
        catalog_hash(&updated),
        tool_schema(&updated, "echo"),
    );
    let error = session
        .invoke(&failed_call, &authorized(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(error, InvocationError::Uncertain { .. }));
    let source = std::error::Error::source(&error).expect("transport cause is retained");
    assert!(source.source().is_some());
    assert!(!error.to_string().contains("never-log-this-url-token"));
    assert!(!format!("{error:?}").contains("never-log-this-url-token"));

    session.close().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[cfg_attr(not(has_python3), ignore = "requires python3 on PATH")]
#[tokio::test]
async fn legacy_initialize_fallback_negotiates_2025_11_25() {
    let _fixture_lock = PROTOCOL_FIXTURE_LOCK.lock().await;
    let root = temp_root();
    let project = ProjectId::new();
    let call_log = root.join("legacy-calls.jsonl");
    let schema_change = root.join("legacy-schema-change");
    let exit_marker = root.join("legacy-server-exited");
    let server = StdioServer {
        program: python(),
        arguments: vec![
            fixture().into_os_string(),
            OsString::from("stdio"),
            OsString::from("--legacy"),
        ],
        working_directory: root.clone(),
        environment: vec![
            (OsString::from("MCP_CALL_LOG"), call_log.into_os_string()),
            (
                OsString::from("MCP_SCHEMA_CHANGE"),
                schema_change.into_os_string(),
            ),
            (
                OsString::from("MCP_EXIT_MARKER"),
                exit_marker.clone().into_os_string(),
            ),
        ],
    };
    // The client probes `server/discover` for a fixed 10 seconds before it falls back, and a
    // starved CI host can miss that window while python starts. Retry the whole connect so only a
    // repeatable failure fails the test.
    let mut attempts = 0;
    let session = loop {
        attempts += 1;
        let endpoint = TransportIdentity::stdio(&server);
        match McpSession::connect_stdio(
            session_key(&root, project, endpoint),
            StdioServer {
                program: server.program.clone(),
                arguments: server.arguments.clone(),
                working_directory: server.working_directory.clone(),
                environment: server.environment.clone(),
            },
            CancellationToken::new(),
        )
        .await
        {
            Ok(session) => break session,
            Err(error) if attempts < 3 => eprintln!("legacy connect attempt {attempts}: {error:?}"),
            Err(error) => panic!("legacy connect failed {attempts} times: {error:?}"),
        }
    };
    assert_eq!(session.negotiated_protocol_version(), "2025-11-25");
    session.close().await.unwrap();
    wait_for_file(&exit_marker).await;
    fs::remove_dir_all(root).unwrap();
}
