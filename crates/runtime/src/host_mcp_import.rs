use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
};
#[cfg(unix)]
use std::{
    ffi::CString,
    os::fd::{AsRawFd as _, FromRawFd as _},
};

use crate::{
    host_mcp_api::{HostMcpImportAction, HostMcpImportClassification, HostMcpImportDecision},
    host_mcp_registry::HostMcpChanges,
    project_root::BoundProjectRoot,
};

#[cfg(all(test, unix))]
mod tests;

#[cfg(unix)]
fn open_project_mcp_file(root: &BoundProjectRoot) -> io::Result<File> {
    let name = CString::new(".mcp.json").map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: the root directory descriptor is live and name is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            root.directory().as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh descriptor owned by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(windows)]
fn open_project_mcp_file(root: &BoundProjectRoot) -> io::Result<File> {
    let path = hull_core::ProjectRelativePath::new(".mcp.json")
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    crate::project_root::windows::open_relative_file(root.directory(), &path)
}

pub(crate) fn read_project_mcp_import(
    root: &BoundProjectRoot,
) -> io::Result<(Vec<u8>, BTreeMap<String, Value>)> {
    root.verify_current()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "project root changed"))?;
    let file = match open_project_mcp_file(root) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            root.verify_current()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "project root changed"))?;
            return Ok((Vec::new(), BTreeMap::new()));
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid project MCP configuration",
        ));
    }
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid project MCP configuration",
        ));
    }
    root.verify_current()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "project root changed"))?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid project MCP configuration",
        )
    })?;
    let object = document.as_object().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid project MCP configuration",
        )
    })?;
    let servers = match object.get("mcpServers") {
        None => BTreeMap::new(),
        Some(Value::Object(servers)) => servers.clone().into_iter().collect(),
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid project MCP configuration",
            ));
        }
    };
    Ok((bytes, servers))
}

pub(crate) fn prepare_project_mcp_server(
    root: &BoundProjectRoot,
    source: &Value,
) -> io::Result<Value> {
    let mut value = source.clone();
    if value
        .get("type")
        .is_none_or(|kind| kind.as_str() == Some("stdio"))
    {
        let cwd = root.path().to_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "project root is not UTF-8")
        })?;
        value
            .as_object_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid MCP server"))?
            .insert("cwd".into(), cwd.into());
    }
    Ok(value)
}

pub(crate) fn project_import_changes(
    root: &BoundProjectRoot,
    source: &BTreeMap<String, Value>,
    registry: &BTreeMap<String, Value>,
    decisions: &[HostMcpImportDecision],
    valid: impl Fn(&str, &Value) -> bool,
) -> io::Result<HostMcpChanges> {
    let mut changes = BTreeMap::new();
    let mut selected = std::collections::BTreeSet::new();
    for decision in decisions {
        if !selected.insert(&decision.source_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "duplicate import decision",
            ));
        }
        if decision.action == HostMcpImportAction::Skip {
            continue;
        }
        let name = &decision.source_name;
        let value = source
            .get(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "import source changed"))?;
        let value = prepare_project_mcp_server(root, value)?;
        if !valid_import_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid MCP server name",
            ));
        }
        let destination = match &decision.action {
            HostMcpImportAction::Skip => continue,
            HostMcpImportAction::Import | HostMcpImportAction::Replace => name,
            HostMcpImportAction::Rename(new_name) => new_name,
        };
        if !valid_import_name(destination) || !valid(destination, &value) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid MCP server",
            ));
        }
        let current = registry.get(destination);
        let classification = match current {
            None => HostMcpImportClassification::New,
            Some(existing) if existing == &value => HostMcpImportClassification::Identical,
            Some(_) => HostMcpImportClassification::Conflict,
        };
        match (&decision.action, classification) {
            (
                HostMcpImportAction::Import | HostMcpImportAction::Rename(_),
                HostMcpImportClassification::New,
            )
            | (HostMcpImportAction::Replace, HostMcpImportClassification::Conflict) => {}
            (_, HostMcpImportClassification::Identical) => continue,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "MCP import conflict",
                ));
            }
        }
        if changes
            .insert(destination.clone(), (current.cloned(), Some(value)))
            .is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "MCP import conflict",
            ));
        }
    }
    Ok(changes)
}

pub(crate) fn valid_import_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
