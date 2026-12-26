//! Agent access to the host MCP registry that Settings manages.

use super::{invalid_tool_arguments, schema as tool_schema, tool_error, tool_success};
use crate::{
    HostMcpCallOutcome, HostMcpEdit, HostMcpRecordedStatus, HostMcpSummary, HostMcpTestResult,
    HostMcpTransport, McpFieldChange, Runtime, RuntimeError,
};
use hull_core::{ToolCall, ToolOutcome, ToolSchema};
use serde::Deserialize;
use std::collections::BTreeMap;

pub(crate) const TOOL_NAME: &str = "mcp_servers";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    List,
    Add,
    SetEnabled,
    Remove,
    Test,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: Action,
    name: Option<String>,
    transport: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    cwd: Option<String>,
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    enabled: Option<bool>,
    revision: Option<String>,
}

pub(crate) fn schema() -> ToolSchema {
    let text =
        |description: &str| serde_json::json!({"type": "string", "description": description});
    let map = |description: &str| serde_json::json!({"type": "object", "description": description});
    tool_schema(
        TOOL_NAME,
        serde_json::json!({
            "type": "object",
            "description": "List and manage the MCP servers Hull shares with every agent (the same list as Settings > MCP servers). `list` returns each server's name, transport, enabled flag, discovery status, last call outcome and revision; configured values are never shown. The discovery status is what Hull saw when it last connected, so `not_observed` means no connection was recorded, not that the server is down. `connecting` means it has not answered yet: its tools join code_mode once it does. `last_call` is independent: `unknown` means no completed call was observed, while `succeeded`, `failed`, and `needs_sign_in` report the latest call this session. `test` connects once, as Settings > MCP servers Test does, and returns the live result with the tool names without changing `last_call`. `add` saves a new stdio server (command, args, env, optional cwd) or HTTP server (url, headers) and connects it; its tools then become available to every agent through code_mode. Hull reads only its own list: it does not load a project's .mcp.json or Claude Code's or Codex's settings, so when the user asks for a server from one, add it here. `set_enabled` and `remove` need the revision from the latest `list`. Tool arguments are kept in the transcript: stdio servers already inherit the user's login-shell environment, so do not copy secrets into env or headers; write ${VAR} or ${VAR:-default}, which Hull reads from that environment. An HTTP server whose discovery status or last call is needs_sign_in must be signed in from Settings > MCP servers.",
            "properties": {
                "action": {"type": "string", "enum": ["list", "add", "set_enabled", "remove", "test"]},
                "name": text("Server name. Required except for list."),
                "transport": {"type": "string", "enum": ["stdio", "http"], "description": "Required for add."},
                "command": text("stdio: program to run."),
                "args": {"type": "array", "items": {"type": "string"}, "description": "stdio: program arguments."},
                "env": map("stdio: environment variables, string values."),
                "cwd": text("stdio: absolute working directory. Defaults to the home folder."),
                "url": text("http: server URL."),
                "headers": map("http: request headers, string values."),
                "enabled": {"type": "boolean", "description": "add: defaults to true. Required for set_enabled."},
                "revision": text("set_enabled and remove: revision from the latest list.")
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn execute(runtime: &Runtime, call: &ToolCall) -> ToolOutcome {
    let Ok(arguments) = serde_json::from_value::<Arguments>(call.arguments().clone()) else {
        return invalid_tool_arguments();
    };
    let result = match arguments.action {
        Action::List => return list(runtime, None).await,
        Action::Test => {
            let Some(name) = arguments.name else {
                return invalid_tool_arguments();
            };
            return test(runtime, name).await;
        }
        Action::Add => add(runtime, arguments).await,
        Action::SetEnabled => match (arguments.name, arguments.enabled, arguments.revision) {
            (Some(name), Some(enabled), Some(revision)) => runtime
                .set_host_mcp_enabled(name.clone(), enabled, revision)
                .await
                .map(|()| Some(name)),
            _ => return invalid_tool_arguments(),
        },
        Action::Remove => match (arguments.name, arguments.revision) {
            (Some(name), Some(revision)) => runtime
                .remove_host_mcp_server(name, revision)
                .await
                .map(|()| None),
            _ => return invalid_tool_arguments(),
        },
    };
    match result {
        Ok(Some(name)) => list(runtime, Some(&name)).await,
        Ok(None) => tool_success("Removed.".into()),
        Err(error) => failure(&error),
    }
}

async fn add(runtime: &Runtime, arguments: Arguments) -> Result<Option<String>, RuntimeError> {
    let (Some(name), Some(transport)) = (arguments.name, arguments.transport) else {
        return Err(RuntimeError::InvalidToolRegistration);
    };
    let transport = match transport.as_str() {
        "stdio" => HostMcpTransport::Stdio,
        "http" => HostMcpTransport::Http,
        _ => return Err(RuntimeError::InvalidToolRegistration),
    };
    let set =
        |value: Option<String>| value.map_or(McpFieldChange::Preserve, McpFieldChange::Replace);
    let edit = HostMcpEdit {
        transport,
        command: set(arguments.command),
        args: non_empty(arguments.args),
        cwd: set(arguments.cwd),
        endpoint: set(arguments.url),
        env: non_empty(arguments.env),
        headers: non_empty(arguments.headers),
        enabled: arguments.enabled.unwrap_or(true),
    };
    runtime
        .save_host_mcp_server(None, name.clone(), edit, None)
        .await
        .map(|()| Some(name))
}

fn non_empty<T: Default + PartialEq>(value: T) -> McpFieldChange<T> {
    if value == T::default() {
        McpFieldChange::Preserve
    } else {
        McpFieldChange::Replace(value)
    }
}

async fn list(runtime: &Runtime, only: Option<&str>) -> ToolOutcome {
    // Read first: a server that finishes meanwhile still reads as connecting, never as unseen.
    let connecting = runtime.connecting_host_mcp();
    match runtime.host_mcp_summaries().await {
        Ok(servers) => {
            let rows = servers
                .iter()
                .filter(|server| only.is_none_or(|name| server.name == name))
                .map(|server| {
                    let mut row = summary_json(server);
                    if server.enabled
                        && server.status != HostMcpRecordedStatus::ToolsListed
                        && connecting.contains(&server.name)
                    {
                        row["status"] = "connecting".into();
                    }
                    row
                })
                .collect::<Vec<_>>();
            tool_success(serde_json::Value::Array(rows).to_string())
        }
        Err(error) => failure(&error),
    }
}

async fn test(runtime: &Runtime, name: String) -> ToolOutcome {
    let mut result = match runtime.test_host_mcp_server(name.clone()).await {
        Ok(HostMcpTestResult::Connected(tools)) => {
            serde_json::json!({"status": "tools_listed", "tools": tools})
        }
        Ok(HostMcpTestResult::Failed(reason)) => {
            serde_json::json!({"status": "failed", "reason": format!("{reason:?}")})
        }
        Err(error) => return failure(&error),
    };
    let servers = match runtime.host_mcp_servers().await {
        Ok(servers) => servers,
        Err(error) => return failure(&error),
    };
    let Some(server) = servers.iter().find(|server| server.name == name) else {
        return failure(&RuntimeError::McpRegistryChanged);
    };
    // A live test can only say it could not connect; the last attempt recorded why.
    if result["status"] == "failed"
        && let Some(recorded) = &server.failure
    {
        result["reason"] = recorded.clone().into();
    }
    result["last_call"] = call_status(server.last_call).into();
    tool_success(result.to_string())
}

fn call_status(outcome: HostMcpCallOutcome) -> &'static str {
    match outcome {
        HostMcpCallOutcome::Unknown => "unknown",
        HostMcpCallOutcome::Succeeded => "succeeded",
        HostMcpCallOutcome::Failed => "failed",
        HostMcpCallOutcome::NeedsSignIn => "needs_sign_in",
    }
}

fn summary_json(server: &HostMcpSummary) -> serde_json::Value {
    let fields = server.fields;
    let configured = [
        ("command", fields.command),
        ("args", fields.args),
        ("cwd", fields.cwd),
        ("url", fields.endpoint),
        ("env", fields.env),
        ("headers", fields.headers),
    ]
    .into_iter()
    .filter_map(|(field, present)| present.then_some(field))
    .collect::<Vec<_>>();
    serde_json::json!({
        "name": server.name,
        "reason": server.failure,
        "transport": match server.transport {
            HostMcpTransport::Stdio => "stdio",
            HostMcpTransport::Http => "http",
            HostMcpTransport::Unknown => "unknown",
        },
        "enabled": server.enabled,
        "last_call": call_status(server.last_call),
        "status": match server.status {
            HostMcpRecordedStatus::NotObserved => "not_observed",
            HostMcpRecordedStatus::ToolsListed => "tools_listed",
            HostMcpRecordedStatus::Skipped => "failed",
            HostMcpRecordedStatus::NeedsSignIn => "needs_sign_in",
        },
        "revision": server.revision,
        "configured": configured,
    })
}

fn failure(error: &RuntimeError) -> ToolOutcome {
    match error {
        RuntimeError::McpRegistryChanged => tool_error(
            "mcp_registry_changed",
            "A server with that name already exists, or it changed since it was listed. List the servers and use the current name and revision.",
        ),
        RuntimeError::InvalidToolRegistration => tool_error(
            "invalid_mcp_server",
            "The request or server settings are invalid. add needs a name and transport; stdio needs a command, and any cwd must be an existing absolute folder; http needs an http(s) url; the two cannot be mixed. Nothing was changed.",
        ),
        RuntimeError::McpSavedRefreshFailed => tool_error("mcp_refresh_failed", error.to_string()),
        _ => tool_error(
            "mcp_servers_failed",
            "The MCP servers could not be read or changed.",
        ),
    }
}
