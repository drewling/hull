use serde_json::Value;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt as _;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, Read},
    path::Path,
};
#[cfg(unix)]
use std::{
    fs,
    io::Write,
    os::{fd::AsRawFd as _, unix::fs::OpenOptionsExt as _},
};

pub(crate) type HostMcpChanges = BTreeMap<String, (Option<Value>, Option<Value>)>;

#[cfg(windows)]
mod windows;

#[cfg(all(test, unix))]
mod tests;

fn invalid_config() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid host MCP configuration")
}

#[cfg(windows)]
pub(super) fn clone_pinned_data_root(runtime: &crate::Runtime) -> io::Result<std::fs::File> {
    let guard = runtime
        .inner
        .data_root_guard
        .lock()
        .map_err(|_| io::Error::other("data root guard is unavailable"))?;
    guard
        .as_ref()
        .ok_or_else(|| io::Error::other("data root guard is unavailable"))?
        .try_clone_directory()
}

fn read_document(data_dir: &Path) -> io::Result<Value> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    #[cfg(windows)]
    options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    let file = match options.open(data_dir.join("mcp.json")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({"mcpServers": {}}));
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    #[cfg(windows)]
    let metadata = crate::project_root::windows::reject_reparse(metadata)?;
    if !metadata.is_file() {
        return Err(invalid_config());
    }
    read_value(file)
}

fn read_value(mut file: impl Read) -> io::Result<Value> {
    let mut bytes = Vec::new();
    file.by_ref()
        .take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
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

#[cfg(windows)]
pub(crate) fn read_host_mcp_registry_pinned(
    data_root: &std::fs::File,
) -> io::Result<BTreeMap<String, Value>> {
    windows::read(data_root)
}

#[cfg(unix)]
pub(crate) fn apply_host_mcp_changes(
    data_dir: &Path,
    changes: &HostMcpChanges,
    expected_registry: &BTreeMap<String, Value>,
    validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    validate_changes(changes)?;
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
    let document = read_document(data_dir)?;
    let bytes = updated_bytes(document, changes, expected_registry, validate_source)?;
    let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(data_dir.join("mcp.json"))
        .map_err(|error| error.error)?;
    Ok(())
}

fn validate_changes(changes: &HostMcpChanges) -> io::Result<()> {
    if changes.iter().any(|(name, (_, replacement))| {
        name.trim().is_empty() || replacement.as_ref().is_some_and(|value| !value.is_object())
    }) {
        return Err(invalid_config());
    }
    Ok(())
}

fn updated_bytes(
    mut document: Value,
    changes: &HostMcpChanges,
    expected_registry: &BTreeMap<String, Value>,
    validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    validate_changes(changes)?;
    let root = document.as_object_mut().ok_or_else(invalid_config)?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(serde_json::Map::new()))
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
    Ok(bytes)
}

#[cfg(windows)]
pub(crate) fn apply_host_mcp_changes_pinned(
    root: &std::fs::File,
    changes: &HostMcpChanges,
    expected_registry: &BTreeMap<String, Value>,
    validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    validate_changes(changes)?;
    windows::apply(root, changes, expected_registry, validate_source)
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn reads_an_empty_or_existing_host_registry_without_creating_a_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mcp.json");
        assert!(read_host_mcp_registry(directory.path()).unwrap().is_empty());
        assert!(!path.exists());
        let document = br#"{"mcpServers":{"fixture":{}}}"#;
        std::fs::write(&path, document).unwrap();
        let servers = read_host_mcp_registry(directory.path()).unwrap();
        assert_eq!(
            servers.keys().map(String::as_str).collect::<Vec<_>>(),
            ["fixture"]
        );
        assert_eq!(std::fs::read(path).unwrap(), document);
    }
}

#[cfg(not(unix))]
pub(crate) fn apply_host_mcp_changes(
    _data_dir: &Path,
    _changes: &HostMcpChanges,
    _expected_registry: &BTreeMap<String, Value>,
    _validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "host MCP registry updates are unavailable on this platform",
    ))
}
