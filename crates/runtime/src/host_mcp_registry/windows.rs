use super::{HostMcpChanges, read_value, updated_bytes};
use hull_store::PrivateDataFile;
use serde_json::Value;
use std::{fs::File, io};

const MCP_FILE: &str = "mcp.json";
const MCP_LOCK: &str = "mcp.lock";

pub(super) fn read(root: &File) -> io::Result<std::collections::BTreeMap<String, Value>> {
    let file = PrivateDataFile::new(root, MCP_FILE)?;
    let snapshot = file.load(crate::MAX_PROJECT_FILE_BYTES)?;
    let Some(bytes) = snapshot.bytes() else {
        return Ok(std::collections::BTreeMap::new());
    };
    let document = read_value(bytes)?;
    let root = document.as_object().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "invalid host MCP configuration")
    })?;
    match root.get("mcpServers") {
        None => Ok(std::collections::BTreeMap::new()),
        Some(Value::Object(servers)) => Ok(servers.clone().into_iter().collect()),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid host MCP configuration",
        )),
    }
}

pub(super) fn apply(
    root: &File,
    changes: &HostMcpChanges,
    expected_registry: &std::collections::BTreeMap<String, Value>,
    validate_source: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let file = PrivateDataFile::new(root, MCP_FILE)?;
    let lock = file.lock(MCP_LOCK)?;
    let snapshot = lock.snapshot(crate::MAX_PROJECT_FILE_BYTES)?;
    let document = match snapshot.bytes() {
        Some(bytes) => read_value(bytes)?,
        None => serde_json::json!({"mcpServers": {}}),
    };
    let bytes = updated_bytes(document, changes, expected_registry, validate_source)?;
    lock.replace(&snapshot, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DataRootGuard;
    use std::{
        collections::BTreeMap,
        io::{Read as _, Write as _},
        os::windows::ffi::OsStrExt as _,
        os::windows::fs::OpenOptionsExt as _,
        os::windows::io::FromRawHandle as _,
        process::Command,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{
            CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
    };

    struct ScratchRoot {
        _guard: DataRootGuard,
        root: File,
        path: std::path::PathBuf,
        _scratch: tempfile::TempDir,
    }

    fn scratch_root() -> ScratchRoot {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("private-root");
        let guard = crate::prepare_data_root(&path).unwrap();
        let root = guard.try_clone_directory().unwrap();
        ScratchRoot {
            _guard: guard,
            root,
            path,
            _scratch: scratch,
        }
    }

    fn write_private(root: &File, bytes: &[u8]) {
        let file = PrivateDataFile::new(root, MCP_FILE).unwrap();
        let lock = file.lock(MCP_LOCK).unwrap();
        let snapshot = lock.snapshot(crate::MAX_PROJECT_FILE_BYTES).unwrap();
        lock.replace(&snapshot, bytes).unwrap();
    }

    fn broad_acl_file(path: &std::path::Path, bytes: &[u8]) {
        let sddl: Vec<u16> = "D:P(A;;FA;;;WD)\0".encode_utf16().collect();
        let mut descriptor = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &mut attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        unsafe { LocalFree(descriptor.cast()) };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        let mut file = unsafe { File::from_raw_handle(handle.cast()) };
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
    }

    fn existing_registry(root: &File) -> BTreeMap<String, Value> {
        let file = PrivateDataFile::new(root, MCP_FILE).unwrap();
        let snapshot = file.load(crate::MAX_PROJECT_FILE_BYTES).unwrap();
        snapshot
            .bytes()
            .map(|bytes| read_value(bytes).unwrap())
            .unwrap_or_default()
            .get("mcpServers")
            .and_then(Value::as_object)
            .map(|servers| servers.clone().into_iter().collect())
            .unwrap_or_default()
    }

    #[test]
    fn pinned_read_accepts_absent_and_private_files_without_creating_or_rewriting() {
        let scratch = scratch_root();
        let path = scratch.path.join(MCP_FILE);
        assert!(read(&scratch.root).unwrap().is_empty());
        assert!(!path.exists());

        let bytes = br#"{"mcpServers":{"fixture":{"command":"synthetic"}}}"#;
        write_private(&scratch.root, bytes);
        assert_eq!(
            read(&scratch.root).unwrap()["fixture"]["command"],
            "synthetic"
        );
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn pinned_read_refuses_broad_acl_and_malformed_or_oversize_bytes_unchanged() {
        let scratch = scratch_root();
        let path = scratch.path.join(MCP_FILE);
        let broad = b"{\"mcpServers\":{\"synthetic\":{}}}";
        broad_acl_file(&path, broad);
        let error = read(&scratch.root).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&path).unwrap(), broad);
        std::fs::remove_file(&path).unwrap();

        let malformed = b"{ malformed synthetic data";
        write_private(&scratch.root, malformed);
        let error = read(&scratch.root).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read(&path).unwrap(), malformed);
        std::fs::remove_file(&path).unwrap();

        let oversize = vec![b' '; crate::MAX_PROJECT_FILE_BYTES + 1];
        write_private(&scratch.root, &oversize);
        let error = read(&scratch.root).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read(&path).unwrap(), oversize);
    }

    #[test]
    fn startup_reports_unsafe_registry_without_registering_any_server() {
        let scratch = scratch_root();
        let path = scratch.path.join(MCP_FILE);
        let original = br#"{"mcpServers":{"untrusted":{"command":"synthetic"}}}"#;
        broad_acl_file(&path, original);
        let (registrations, failures) =
            crate::project_mcp_config::host_mcp_servers_pinned_for_startup(
                &scratch.root,
                &scratch.path,
            );
        assert!(
            !registrations
                .iter()
                .any(|registration| registration.key.server() == "untrusted")
        );
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].server, "mcp.json");
        assert_eq!(
            failures[0].reason,
            "MCP configuration could not be safely read. Check its contents and owner-only permissions, then restart Hull"
        );
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn managed_registry_creates_a_private_snapshot_and_retains_headers() {
        let scratch = scratch_root();
        let declaration = serde_json::json!({
            "type": "http",
            "url": "https://mcp.invalid",
            "headers": { "Authorization": "synthetic-header" },
        });
        let changes = BTreeMap::from([("fixture".into(), (None, Some(declaration.clone())))]);
        apply(&scratch.root, &changes, &BTreeMap::new(), || Ok(())).unwrap();
        assert_eq!(existing_registry(&scratch.root)["fixture"], declaration);
    }

    #[test]
    fn broad_acl_is_rejected_before_json_parse_and_preserved() {
        let scratch = scratch_root();
        let path = scratch.path.join(MCP_FILE);
        let original = b"{ invalid synthetic credential bytes";
        broad_acl_file(&path, original);
        let changes = BTreeMap::from([(
            "fixture".to_owned(),
            (None, Some(serde_json::json!({"command":"synthetic"}))),
        )]);
        let error = apply(&scratch.root, &changes, &BTreeMap::new(), || Ok(())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn corrupt_private_registry_is_refused_and_preserved() {
        let scratch = scratch_root();
        let original = b"{ invalid synthetic configuration";
        write_private(&scratch.root, original);
        let changes = BTreeMap::from([(
            "fixture".into(),
            (None, Some(serde_json::json!({"command":"synthetic"}))),
        )]);
        let error = apply(&scratch.root, &changes, &BTreeMap::new(), || Ok(())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::read(scratch.path.join(MCP_FILE)).unwrap(),
            original
        );
    }

    #[test]
    fn stale_registry_revision_does_not_replace_existing_bytes() {
        let scratch = scratch_root();
        let original = br#"{"mcpServers":{"old":{"command":"old"}}}"#;
        write_private(&scratch.root, original);
        let changes = BTreeMap::from([(
            "new".to_owned(),
            (None, Some(serde_json::json!({"command":"new"}))),
        )]);
        let error = apply(&scratch.root, &changes, &BTreeMap::new(), || Ok(())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read(scratch.path.join(MCP_FILE)).unwrap(),
            original
        );
    }

    #[test]
    fn active_writer_is_refused_and_its_edit_is_preserved() {
        let scratch = scratch_root();
        let original = br#"{"mcpServers":{"old":{"command":"before"}}}"#;
        write_private(&scratch.root, original);
        let expected = existing_registry(&scratch.root);
        let path = scratch.path.join(MCP_FILE);
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();
        let edited = br#"{"mcpServers":{"old":{"command":"writer-edit"}}}"#;
        writer.set_len(0).unwrap();
        writer.write_all(edited).unwrap();
        writer.sync_all().unwrap();
        let changes = BTreeMap::from([(
            "old".to_owned(),
            (
                Some(expected["old"].clone()),
                Some(serde_json::json!({"command":"after"})),
            ),
        )]);
        let error = apply(&scratch.root, &changes, &expected, || Ok(())).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
        assert_eq!(std::fs::read(path).unwrap(), edited);
    }

    #[test]
    fn existing_readers_keep_old_registry_across_atomic_replace() {
        let scratch = scratch_root();
        let original = br#"{"mcpServers":{"old":{"command":"before"}}}"#;
        write_private(&scratch.root, original);
        let path = scratch.path.join(MCP_FILE);
        let mut reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();
        let expected = existing_registry(&scratch.root);
        let changes = BTreeMap::from([(
            "old".to_owned(),
            (
                Some(expected["old"].clone()),
                Some(serde_json::json!({"command":"after"})),
            ),
        )]);
        apply(&scratch.root, &changes, &expected, || Ok(())).unwrap();
        let mut old = Vec::new();
        reader.read_to_end(&mut old).unwrap();
        assert_eq!(old, original);
        let current: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(current["mcpServers"]["old"]["command"], "after");
    }

    #[test]
    fn cross_process_lock_serializes_registry_updates() {
        let scratch = scratch_root();
        let original = br#"{"mcpServers":{"old":{"command":"before"}}}"#;
        write_private(&scratch.root, original);
        let expected = existing_registry(&scratch.root);
        let marker = scratch.path.join("lock-ready");
        let (_, module) = module_path!().split_once("::").unwrap();
        let test = format!("{module}::lock_probe_entry");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env("HULL_MCP_PRIVATE_LOCK_PROBE", &scratch.path)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("lock probe exited before acquiring lock: {status}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists(), "lock probe did not acquire lock");
        let changes = BTreeMap::from([(
            "old".to_owned(),
            (
                Some(expected["old"].clone()),
                Some(serde_json::json!({"command":"after"})),
            ),
        )]);
        let start = Instant::now();
        apply(&scratch.root, &changes, &expected, || Ok(())).unwrap();
        let blocked_for = start.elapsed();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "lock probe child failed: {status}");
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                let _ = child.wait();
                panic!("lock probe child failed to release lock");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(blocked_for >= Duration::from_millis(300));
    }

    #[test]
    fn lock_probe_entry() {
        let Some(path) = std::env::var_os("HULL_MCP_PRIVATE_LOCK_PROBE") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let guard = crate::prepare_data_root(&path).unwrap();
        let root = guard.try_clone_directory().unwrap();
        let file = PrivateDataFile::new(&root, MCP_FILE).unwrap();
        let lock = file.lock(MCP_LOCK).unwrap();
        std::fs::write(path.join("lock-ready"), b"ready").unwrap();
        std::thread::sleep(Duration::from_millis(700));
        drop(lock);
    }
}
