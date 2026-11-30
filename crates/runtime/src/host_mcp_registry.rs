use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd as _, unix::fs::OpenOptionsExt as _},
    path::Path,
};

use serde_json::{Map, Value};

pub(crate) type HostMcpChanges = BTreeMap<String, (Option<Value>, Option<Value>)>;

#[cfg(test)]
mod tests;

fn invalid_config() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid host MCP configuration")
}

fn read_document(data_dir: &Path) -> io::Result<Value> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(data_dir.join("mcp.json"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({"mcpServers": {}}));
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(invalid_config());
    }
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(invalid_config());
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid_config())
}

pub(crate) fn read_host_mcp_registry(data_dir: &Path) -> io::Result<BTreeMap<String, Value>> {
    let document = read_document(data_dir)?;
    let root = document.as_object().ok_or_else(invalid_config)?;
    match root.get("mcpServers") {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(servers)) => Ok(servers.clone().into_iter().collect()),
        Some(_) => Err(invalid_config()),
    }
}

pub(crate) fn apply_host_mcp_changes(
    data_dir: &Path,
    changes: &HostMcpChanges,
    expected_registry: &BTreeMap<String, Value>,
    validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    if changes.iter().any(|(name, (_, replacement))| {
        name.trim().is_empty() || replacement.as_ref().is_some_and(|value| !value.is_object())
    }) {
        return Err(invalid_config());
    }
    fs::create_dir_all(data_dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(data_dir.join("mcp.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(invalid_config());
    }
    // SAFETY: lock is a live file descriptor held until the update finishes.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut document = read_document(data_dir)?;
    let root = document.as_object_mut().ok_or_else(invalid_config)?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(invalid_config)?;
    if servers.len() != expected_registry.len()
        || expected_registry
            .iter()
            .any(|(name, value)| servers.get(name) != Some(value))
        || changes
            .iter()
            .any(|(name, (expected, _))| servers.get(name) != expected.as_ref())
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "MCP server changed or already exists",
        ));
    }
    validate_source()?;
    for (name, (_, replacement)) in changes {
        if let Some(server) = replacement {
            servers.insert(name.clone(), server.clone());
        } else {
            servers.remove(name);
        }
    }
    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| invalid_config())?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(invalid_config());
    }
    let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(data_dir.join("mcp.json"))
        .map_err(|error| error.error)?;
    Ok(())
}
