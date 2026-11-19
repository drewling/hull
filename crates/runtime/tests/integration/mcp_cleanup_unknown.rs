#![cfg(unix)]

use hull_core::{ContentHash, ProjectId};
use hull_mcp::StdioServer;
use hull_runtime::{McpServerRegistration, Runtime, ShutdownMode};
use hull_store::Store;
use std::{fs, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
};

const BLOCKED_DISCOVERY_SERVER: &str = r#"import json,os,socket,sys

def reply(message, result=None, error=None):
    response = {"jsonrpc":"2.0", "id":message["id"]}
    if error is not None:
        response["error"] = error
    else:
        response["result"] = result
    print(json.dumps(response), flush=True)

with open(os.environ["MCP_START_MARKER"], "w", encoding="utf-8") as marker:
    marker.write(str(os.getpid()) + "\n")
try:
    for line in sys.stdin:
        message = json.loads(line)
        method = message.get("method")
        request_id = message.get("id")
        if method == "notifications/exit":
            break
        if request_id is None:
            continue
        if method == "server/discover":
            reply(message, {"resultType":"complete", "supportedVersions":["2026-07-28","2025-11-25"], "capabilities":{"tools":{"listChanged":True}}, "ttlMs":0, "cacheScope":"private"})
        elif method == "initialize":
            reply(message, {"protocolVersion":message.get("params",{}).get("protocolVersion","2025-11-25"), "capabilities":{"tools":{"listChanged":True}}, "serverInfo":{"name":"blocked-discovery-fixture","version":"0.1.0"}})
        elif method == "tools/list":
            reply(message, error={"code":-32603,"message":"discovery failed"})
        else:
            reply(message, {})
finally:
    host, port = os.environ["MCP_EXIT_NOTIFY"].rsplit(":", 1)
    with socket.create_connection((host, int(port)), timeout=30) as connection:
        connection.sendall(b"r")
        if connection.recv(1) != b"1":
            raise SystemExit(1)
    with open(os.environ["MCP_EXIT_MARKER"], "w", encoding="utf-8"):
        pass
"#;

#[tokio::test]
async fn runtime_reports_unconfirmed_cleanup_after_mcp_discovery_failure() {
    let scratch = tempfile::tempdir().unwrap();
    let gate = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let project = ProjectId::new();
    let runtime = start_runtime_with_blocked_candidate(scratch.path(), &gate, project).await;
    let failures = runtime.project_mcp_failures(project);
    let (ready, released, marker, process_exited) =
        release_blocked_candidate(&gate, scratch.path()).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    assert!(ready, "candidate should enter the cleanup gate");
    assert!(released, "cleanup gate should be released");
    assert!(marker, "candidate should write its exit marker");
    assert!(
        process_exited,
        "blocked MCP child should exit after release"
    );
    let failures = failures.unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].server, "fixture");
    assert_eq!(
        failures[0].reason,
        "MCP server discovery failed and candidate cleanup could not be confirmed"
    );
}

async fn start_runtime_with_blocked_candidate(
    root: &Path,
    gate: &TcpListener,
    project: ProjectId,
) -> Runtime {
    use tokio_util::sync::CancellationToken;

    let server_script = root.join("blocked-discovery.py");
    fs::write(&server_script, BLOCKED_DISCOVERY_SERVER).unwrap();
    let gate_address = gate.local_addr().unwrap().to_string();
    let start = root.join("candidate-start");
    let exit = root.join("candidate-exit");
    let registration = McpServerRegistration::stdio(
        project,
        "fixture",
        ContentHash::sha256(b"cleanup-unknown-test"),
        StdioServer {
            program: Path::new("python3").to_path_buf(),
            arguments: vec![server_script.as_os_str().to_owned()],
            working_directory: root.to_path_buf(),
            environment: vec![
                ("MCP_START_MARKER".into(), start.as_os_str().to_owned()),
                ("MCP_EXIT_MARKER".into(), exit.as_os_str().to_owned()),
                ("MCP_EXIT_NOTIFY".into(), gate_address.into()),
            ],
        },
    );
    let shell_environment = hull_runtime::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    Runtime::new_with_mcp_servers(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        vec![registration],
        Some(shell_environment),
    )
    .await
    .unwrap()
}

async fn release_blocked_candidate(gate: &TcpListener, root: &Path) -> (bool, bool, bool, bool) {
    let Ok(Ok((mut connection, _))) =
        tokio::time::timeout(Duration::from_secs(15), gate.accept()).await
    else {
        return (false, false, false, false);
    };
    let mut ready = [0_u8; 1];
    let ready = tokio::time::timeout(Duration::from_secs(5), connection.read_exact(&mut ready))
        .await
        .is_ok()
        && ready == *b"r";
    let released = connection.write_all(b"1").await.is_ok();
    let exit = root.join("candidate-exit");
    let marker = tokio::time::timeout(Duration::from_secs(10), async {
        while !exit.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    let process_id = fs::read_to_string(root.join("candidate-start"))
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok());
    let process_exited = match process_id {
        Some(process_id) => wait_for_process_exit(process_id).await,
        None => false,
    };
    (ready, released, marker, process_exited)
}

async fn wait_for_process_exit(process_id: u32) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = Command::new("/bin/kill")
                .arg("-0")
                .arg(process_id.to_string())
                .status()
                .await;
            if !status.is_ok_and(|status| status.success()) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or(false)
}
