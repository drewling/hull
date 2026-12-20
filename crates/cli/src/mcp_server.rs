//! `hull mcp`: a stdio MCP server that lets a local client list projects, submit work and read
//! its status and result. Each tool call is a CLI command forwarded to the running app, so the
//! work is the app's own and appears there.

use super::{CliError, execute_in_app};
use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Serves MCP JSON-RPC lines from `input` until it closes, answering on `output`.
///
/// # Errors
/// Returns an error when reading the client or writing an answer fails.
pub async fn serve_mcp(
    data_dir: &Path,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<(), CliError> {
    let io_error = |error: std::io::Error| CliError(format!("MCP stdio: {error}"));
    let mut lines = BufReader::new(input).lines();
    while let Some(line) = lines.next_line().await.map_err(io_error)? {
        if line.trim().is_empty() {
            continue;
        }
        let Some(answer) = answer(data_dir, &line).await else {
            continue;
        };
        let mut bytes = answer.to_string().into_bytes();
        bytes.push(b'\n');
        output.write_all(&bytes).await.map_err(io_error)?;
        output.flush().await.map_err(io_error)?;
    }
    Ok(())
}

// Notifications and client responses get no answer.
async fn answer(data_dir: &Path, line: &str) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(rpc_error(&Value::Null, -32700, "invalid JSON"));
    };
    let id = message.get("id")?.clone();
    let method = message["method"].as_str()?;
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOL_VERSIONS
                .into_iter()
                .find(|version| *version == requested)
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "hull", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Submit work to a Hull project, then poll work_status with the returned work_id until status is completed (result is the final answer) or blocked (blocked_reason says why). Hull must be open.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => match command(params) {
            Ok(_) if !access_enabled(data_dir) => tool_result(Err(CliError(
                "Hull MCP access is off. Turn on \"Hull MCP server\" in Hull's Settings under MCP servers."
                    .into(),
            ))),
            Ok(args) => {
                let submitted = params["name"] == "submit_work";
                let answer = execute_in_app(data_dir, &args).await;
                tool_result(answer.map(|value| value.map(|value| with_work_id(value, submitted))))
            }
            Err(message) => return Some(rpc_error(&id, -32602, &message)),
        },
        _ => return Some(rpc_error(&id, -32601, "method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

// The Settings switch lives in the app's preferences file; read it per call so a change applies
// to the next tool call without restarting the client.
fn access_enabled(data_dir: &Path) -> bool {
    std::fs::read(data_dir.join("preferences.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|preferences| preferences["hull_mcp_server"] == true)
}

fn tools() -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    json!([
        {
            "name": "list_projects",
            "description": "List Hull projects that work can be submitted to. When next_offset is present, pass it as offset to continue.",
            "inputSchema": { "type": "object", "properties": {
                "offset": { "type": "integer", "minimum": 0, "description": "Optional next_offset from the previous result." }
            } },
        },
        {
            "name": "submit_work",
            "description": "Ask the Hull team to do work in a project. Returns a work_id once the work starts; the work also appears in Hull. Poll work_status with the work_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": string("Project ID from list_projects."),
                    "prompt": string("What the team should do."),
                },
                "required": ["project", "prompt"],
            },
        },
        {
            "name": "work_status",
            "description": "Read the status of submitted work. When status is completed, result holds the final answer; when blocked, blocked_reason says why.",
            "inputSchema": {
                "type": "object",
                "properties": { "work_id": string("work_id returned by submit_work.") },
                "required": ["work_id"],
            },
        },
    ])
}

// The CLI command for a tool call; the app parses and validates it like any CLI request.
fn command(params: &Value) -> Result<Vec<String>, String> {
    let arguments = &params["arguments"];
    let text = |name: &str| {
        arguments[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("{name} must be a string"))
    };
    let words: Vec<String> = match params["name"].as_str() {
        Some("list_projects") => {
            let offset = arguments["offset"]
                .as_u64()
                .map(usize::try_from)
                .transpose()
                .map_err(|_| "offset is too large")?
                .unwrap_or(0);
            if arguments.get("offset").is_some_and(|value| !value.is_u64()) {
                return Err("offset must be a nonnegative integer".into());
            }
            vec!["projects".into(), "--offset".into(), offset.to_string()]
        }
        Some("submit_work") => vec![
            "work".into(),
            "create".into(),
            "--detach".into(),
            "--project".into(),
            text("project")?,
            "--".into(),
            text("prompt")?,
        ],
        Some("work_status") => {
            let work_id = text("work_id")?;
            let (project, task) = work_id
                .split_once('/')
                .ok_or("work_id must be the one submit_work returned")?;
            ["work", "status", "--project", project, "--", task]
                .map(str::to_owned)
                .into()
        }
        _ => return Err("unknown tool".into()),
    };
    Ok(words)
}

// A work ID names the project and the task, which `work status` needs together.
fn with_work_id(mut value: Value, submitted: bool) -> Value {
    if submitted {
        let work_id = format!(
            "{}/{}",
            value["project"].as_str().unwrap_or_default(),
            value["task"].as_str().unwrap_or_default()
        );
        if let Some(fields) = value.as_object_mut() {
            fields.insert("work_id".into(), work_id.into());
        }
    }
    value
}

fn tool_result(result: Result<Option<Value>, CliError>) -> Value {
    let (text, is_error) = match result {
        Ok(Some(value)) => (
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()),
            false,
        ),
        Ok(None) => ("Hull is not open. Open Hull, then try again.".into(), true),
        Err(error) => (error.to_string(), true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
