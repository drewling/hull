use hull_core::ContentHash;
use hull_mcp::{HttpHeaders, StdioServer};
use serde::Deserialize;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::{collections::BTreeMap, ffi::OsString, path::Path};
use thiserror::Error;

use crate::{McpServerFailure, McpServerRegistration};

/// Safe errors for loading MCP server configuration.
#[derive(Debug, Error)]
pub enum HostMcpConfigError {
    #[error("could not read MCP configuration")]
    Read(#[source] std::io::Error),
    #[error("MCP server entry is invalid")]
    Invalid,
    #[error("MCP configuration is invalid")]
    InvalidJson(#[source] serde_json::Error),
}

#[derive(Deserialize)]
struct ProjectMcpServer {
    #[serde(default, rename = "type")]
    transport: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default = "default_enabled")]
    enabled: bool,
    /// Tool name patterns to offer: `name`, `prefix*`, or `!pattern` to leave out.
    #[serde(default)]
    tools: Vec<String>,
}

/// Hull ships Cua Driver beside its own executable and runs it in embedded mode, so macOS
/// attributes its Accessibility and Screen Recording use to Hull and the driver never prompts.
#[cfg(target_os = "macos")]
fn cua_driver() -> Option<PathBuf> {
    let driver = std::env::current_exe().ok()?.with_file_name("cua-driver");
    driver.is_file().then_some(driver)
}
#[cfg(not(target_os = "macos"))]
fn cua_driver() -> Option<std::path::PathBuf> {
    None
}
const CUA_BROWSER_TOOLS: [&str; 3] = ["browser_*", "get_browser_state", "page"];

fn is_enabled_cua_driver(computer_use: &serde_json::Value, driver: &Path) -> bool {
    computer_use["command"] == driver.to_string_lossy().as_ref() && computer_use["enabled"] != false
}

/// The host MCP servers from `mcp.json`.
pub(crate) fn host_mcp_servers(
    data_dir: &Path,
) -> std::io::Result<(Vec<McpServerRegistration>, Vec<McpServerFailure>)> {
    let servers =
        with_builtin_mcp_servers(crate::host_mcp_registry::read_host_mcp_registry(data_dir)?);
    Ok(load_host_mcp_servers(servers))
}

/// Asks macOS, in Hull's name, for the Accessibility and Screen Recording access the built-in
/// computer-use server needs. Each call returns at once; macOS shows its own prompt only while
/// access is undecided, and the user answers it in System Settings.
#[cfg(target_os = "macos")]
pub(super) fn start_cua_perception_setup(computer_use: &serde_json::Value, data_dir: &Path) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STARTED: AtomicBool = AtomicBool::new(false);
    static ACCESS_REQUESTED: AtomicBool = AtomicBool::new(false);
    if let Some(driver) = cua_driver()
        && is_enabled_cua_driver(computer_use, &driver)
        && !STARTED.swap(true, Ordering::AcqRel)
    {
        let data_dir = data_dir.to_owned();
        std::thread::spawn(move || {
            if !ACCESS_REQUESTED.swap(true, Ordering::AcqRel) {
                request_screen_access();
            }
            if let Err(error) = install_cua_perception(&driver, &data_dir) {
                tracing::warn!(%error, "could not install Cua Perception");
                STARTED.store(false, Ordering::Release);
            }
        });
    }
}

#[cfg(target_os = "macos")]
fn request_screen_access() {
    use core_foundation::{
        base::TCFType, boolean::CFBoolean, dictionary::CFDictionary, string::CFString,
    };
    use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrustedWithOptions(
            options: core_foundation::dictionary::CFDictionaryRef,
        ) -> bool;
    }
    let prompt = CFString::new("AXTrustedCheckOptionPrompt");
    let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
    // SAFETY: the documented Accessibility bridge borrows the managed Core Foundation dictionary.
    unsafe {
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
        }
    }
}

/// The pinned signed Cua Perception release. Hull ships for Apple silicon only. The driver checks the catalog's
/// signature and the archive's hashes before it installs anything.
#[cfg(target_os = "macos")]
const CUA_PERCEPTION: &str = "https://github.com/trycua/cua/releases/download/cua-perception-v0.2.1/cua-perception-0.2.1-aarch64-apple-darwin";

#[cfg(target_os = "macos")]
#[derive(Deserialize)]
struct CuaExtensionStatus {
    installed: bool,
}

/// Installs Cua Perception, the local screenshot parser behind computer-use's
/// `parse_visual_regions`, when it is missing. Failed downloads retry after a later refresh.
#[cfg(target_os = "macos")]
fn install_cua_perception(driver: &Path, data_dir: &Path) -> Result<(), String> {
    let driver = &*driver.to_string_lossy();
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .output()
            .map_err(|error| format!("{program}: {error}"))
            .and_then(|output| {
                if output.status.success() {
                    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
                } else {
                    Err(format!("{program} {}: {}", args[0], output.status))
                }
            })
    };
    let status: CuaExtensionStatus = serde_json::from_str(&run(
        driver,
        &["extension", "status", "cua-perception", "--json"],
    )?)
    .map_err(|error| format!("could not read Cua Perception status: {error}"))?;
    if status.installed {
        return Ok(());
    }
    let directory = tempfile::Builder::new()
        .prefix("cua-perception-")
        .tempdir_in(data_dir)
        .map_err(|error| error.to_string())?;
    let catalog = directory.path().join("catalog.json");
    for (suffix, file) in [
        (".catalog.json", catalog.clone()),
        // The catalog names the archive relative to itself.
        (
            ".tar.gz",
            directory
                .path()
                .join("cua-perception-0.2.1-aarch64-apple-darwin.tar.gz"),
        ),
    ] {
        let file = file.to_string_lossy();
        run(
            "/usr/bin/curl",
            &[
                "-fsSL",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "-o",
                &file,
                &format!("{CUA_PERCEPTION}{suffix}"),
            ],
        )?;
    }
    let catalog = catalog.to_string_lossy();
    run(
        driver,
        &[
            "extension",
            "install",
            "cua-perception",
            "--catalog",
            &catalog,
        ],
    )
    .map(drop)
}

/// Adds the built-in `computer-use` and `browser-use` servers, both run by the bundled Cua
/// Driver. An `mcp.json` entry with a command or URL under the same name replaces a built-in;
/// the Settings switch saves only `{"enabled": …}`, which keeps the built-in and its current
/// driver path.
pub(crate) fn with_builtin_mcp_servers(
    mut servers: BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    let driver = cua_driver();
    for (name, tools) in [
        (
            "computer-use",
            CUA_BROWSER_TOOLS.map(|tool| format!("!{tool}")),
        ),
        ("browser-use", CUA_BROWSER_TOOLS.map(str::to_owned)),
    ] {
        let saved = servers.remove(name);
        if let Some(server) = &saved
            && (server.get("command").is_some() || server.get("url").is_some())
        {
            servers.insert(name.to_owned(), server.clone());
        } else if let Some(driver) = &driver
            && let Some(home) = std::env::home_dir()
        {
            let enabled = saved.and_then(|server| server.get("enabled").cloned());
            servers.insert(
                name.to_owned(),
                serde_json::json!({
                    "command": driver,
                    "args": ["mcp", "--embedded", "--direct", "--host-bundle-id", "com.hull.desktop.app"],
                    "cwd": home,
                    "env": {"CUA_DRIVER_EMBEDDED": "1", "CUA_DRIVER_RS_TELEMETRY_ENABLED": "0"},
                    "tools": tools,
                    "enabled": enabled.unwrap_or(true.into()),
                }),
            );
        }
    }
    servers
}

fn default_enabled() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cua_setup_only_accepts_the_enabled_bundled_driver() {
        let driver = Path::new("/Applications/Hull.app/Contents/MacOS/cua-driver");
        assert!(is_enabled_cua_driver(
            &serde_json::json!({ "command": driver, "enabled": true }),
            driver,
        ));
        assert!(!is_enabled_cua_driver(
            &serde_json::json!({ "command": "/usr/local/bin/computer-use", "enabled": true }),
            driver,
        ));
        assert!(!is_enabled_cua_driver(
            &serde_json::json!({ "command": driver, "enabled": false }),
            driver,
        ));
    }
}

pub(crate) fn validate_host_mcp_import(name: &str, value: &serde_json::Value) -> bool {
    let Some(mut server) = value.as_object().cloned() else {
        return false;
    };
    server.insert("enabled".into(), true.into());
    let (registrations, failures) = load_host_mcp_servers(BTreeMap::from([(
        name.to_owned(),
        serde_json::Value::Object(server),
    )]));
    failures.is_empty() && registrations.len() == 1
}

pub(crate) fn load_host_mcp_servers(
    servers: BTreeMap<String, serde_json::Value>,
) -> (Vec<McpServerRegistration>, Vec<McpServerFailure>) {
    let mut registrations = Vec::new();
    let mut failures = Vec::new();
    for (name, value) in servers {
        let parsed = serde_json::from_value::<ProjectMcpServer>(value.clone())
            .map_err(|_| HostMcpConfigError::Invalid)
            .and_then(|server| {
                if !server.enabled {
                    return Ok(None);
                }
                if name.trim().is_empty() {
                    return Err(HostMcpConfigError::Invalid);
                }
                let bytes = serde_json::to_vec(&value).map_err(HostMcpConfigError::InvalidJson)?;
                let revision = ContentHash::sha256(&bytes);
                let registration = match server.transport.as_deref().unwrap_or("stdio") {
                    "stdio" => {
                        let cwd = server.cwd.as_deref().ok_or(HostMcpConfigError::Invalid)?;
                        let cwd = Path::new(cwd);
                        if !cwd.is_absolute() || !cwd.is_dir() {
                            return Err(HostMcpConfigError::Invalid);
                        }
                        parse_stdio_server(cwd, &name, &server, revision)?
                    }
                    "http" if server.cwd.is_none() => parse_http_server(&name, &server, revision)?,
                    _ => return Err(HostMcpConfigError::Invalid),
                };
                Ok(Some(registration.with_tools(server.tools)))
            });
        match parsed {
            Ok(Some(registration)) => registrations.push(registration),
            Ok(None) => {}
            Err(_) => failures.push(McpServerFailure {
                server: name,
                reason: "MCP server configuration is invalid.".into(),
            }),
        }
    }
    (registrations, failures)
}

fn parse_stdio_server(
    project_root: &Path,
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    if server.url.is_some() || !server.headers.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let command = server
        .command
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand_mcp_value)?;
    if command.trim().is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let arguments = server
        .args
        .iter()
        .map(|value| expand_mcp_value(value).map(OsString::from))
        .collect::<Result<Vec<_>, _>>()?;
    let environment = server
        .env
        .iter()
        .map(|(key, value)| {
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                return Err(HostMcpConfigError::Invalid);
            }
            expand_mcp_value(value).map(|value| (OsString::from(key), OsString::from(value)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let config = StdioServer {
        program: command.into(),
        arguments,
        working_directory: project_root.to_path_buf(),
        environment,
    };
    Ok(McpServerRegistration::host_stdio(name, revision, config))
}

fn parse_http_server(
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    if server.command.is_some() || !server.args.is_empty() || !server.env.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let endpoint = server
        .url
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand_mcp_value)?;
    if !crate::host_config::valid_endpoint(&endpoint) {
        return Err(HostMcpConfigError::Invalid);
    }
    let headers = server
        .headers
        .iter()
        .map(|(name, value)| expand_mcp_value(value).map(|value| (name.clone(), value)))
        .collect::<Result<Vec<_>, _>>()?;
    let headers = HttpHeaders::new(headers).map_err(|_| HostMcpConfigError::Invalid)?;
    Ok(McpServerRegistration::host_http(
        name, revision, endpoint, headers,
    ))
}

fn expand_mcp_value(value: &str) -> Result<String, HostMcpConfigError> {
    let mut expanded = String::with_capacity(value.len());
    let mut remaining = value;
    while let Some(start) = remaining.find("${") {
        expanded.push_str(&remaining[..start]);
        let expression = &remaining[start + 2..];
        let Some(end) = expression.find('}') else {
            return Err(HostMcpConfigError::Invalid);
        };
        let tail = &expression[end + 1..];
        let expression = &expression[..end];
        let (name, default) = expression
            .split_once(":-")
            .map_or((expression, None), |(name, default)| (name, Some(default)));
        if name.is_empty()
            || !name
                .chars()
                .all(|character| character == '_' || character.is_ascii_alphanumeric())
        {
            return Err(HostMcpConfigError::Invalid);
        }
        match default {
            Some(default) => expanded.push_str(default),
            None => return Err(HostMcpConfigError::Invalid),
        }
        remaining = tail;
    }
    expanded.push_str(remaining);
    Ok(expanded)
}

#[cfg(test)]
mod tests;

pub(crate) fn valid_server_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
