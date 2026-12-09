use super::cua_driver;
use crate::project_root::windows::reject_reparse;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Once,
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT, System::Threading::CREATE_NO_WINDOW,
};

const VERSION: &str = "0.2.1";
const CATALOG: Asset = Asset {
    leaf: "cua-perception-0.2.1-x86_64-pc-windows-msvc.catalog.json",
    size: 924,
    sha256: "bfb2300ff9da054d522e73351f7b337ba6157ebbe30f029a95a471fc3d13a042",
};
const ARCHIVE: Asset = Asset {
    leaf: "cua-perception-0.2.1-x86_64-pc-windows-msvc.tar.gz",
    size: 421_313_686,
    sha256: "6709579aa3f938e8200c0a51b1abe450d4fda51b09e97517e0cb4c272b5bff37",
};

struct Asset {
    leaf: &'static str,
    size: u64,
    sha256: &'static str,
}

#[derive(Deserialize)]
struct ExtensionStatus {
    installed: bool,
    healthy: bool,
    active_version: Option<String>,
    trust: Option<String>,
}

#[derive(Deserialize)]
struct ExtensionInspection {
    publisher_signature_verified: bool,
    destination: PathBuf,
}

pub(super) fn start_setup(servers: &BTreeMap<String, Value>) {
    let Some(server) = servers
        .get("computer-use")
        .filter(|entry| entry["enabled"] != false)
    else {
        return;
    };
    let Some(driver) = cua_driver()
        .filter(|driver| server["command"].as_str().map(Path::new) == Some(driver.as_path()))
    else {
        return;
    };
    let Some(state) = server["env"]["CUA_DRIVER_RS_HOME"]
        .as_str()
        .map(PathBuf::from)
    else {
        return;
    };
    let Some(package_dir) = driver.parent().and_then(Path::parent) else {
        return;
    };
    let source = package_dir.join("cua-perception");
    if !source.exists() {
        return;
    }
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| runtime.block_on(install(&driver, &state, &source)));
            if let Err(error) = result {
                tracing::warn!(%error, "Windows Cua Perception setup failed");
            }
        });
    });
}

async fn install(driver: &Path, state: &Path, source: &Path) -> io::Result<()> {
    if !reject_reparse(std::fs::symlink_metadata(source)?)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let _state_guard = hull_store::prepare_data_root(state)?;
    if extension_status(driver, state, false)
        .await
        .is_ok_and(is_qualified)
    {
        return Ok(());
    }
    let scratch = tempfile::Builder::new()
        .prefix("perception-")
        .tempdir_in(state)?;
    let stage = scratch.path().join("verified");
    let stage_guard = hull_store::prepare_data_root(&stage)?;
    let directory = stage_guard.try_clone_directory()?;
    for asset in [CATALOG, ARCHIVE] {
        stage_asset(source, &directory, &asset)?;
    }
    let catalog = stage.join(CATALOG.leaf);
    let catalog = catalog.as_os_str();
    let inspection = invoke_driver(
        driver,
        state,
        &[
            OsStr::new("extension"),
            OsStr::new("inspect"),
            OsStr::new("cua-perception"),
            OsStr::new("--catalog"),
            catalog,
            OsStr::new("--json"),
        ],
        Duration::from_secs(30),
    )
    .await?;
    let inspection: ExtensionInspection =
        serde_json::from_slice(&inspection).map_err(io::Error::other)?;
    let expected = state
        .join("extensions")
        .join("cua-perception")
        .join("versions")
        .join(VERSION);
    if !inspection.publisher_signature_verified || inspection.destination != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Perception signature or profile destination was not verified",
        ));
    }
    invoke_driver(
        driver,
        state,
        &[
            OsStr::new("extension"),
            OsStr::new("install"),
            OsStr::new("cua-perception"),
            OsStr::new("--catalog"),
            catalog,
        ],
        Duration::from_secs(180),
    )
    .await?;
    if !is_qualified(extension_status(driver, state, true).await?) {
        return Err(io::Error::other(
            "signed Windows Perception did not pass its self-test",
        ));
    }
    tracing::info!(version = VERSION, "Windows Cua Perception is ready");
    Ok(())
}

fn stage_asset(source: &Path, directory: &std::fs::File, asset: &Asset) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt as _;

    let input = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source.join(asset.leaf))?;
    let metadata = reject_reparse(input.metadata()?)?;
    if !metadata.is_file() || metadata.len() != asset.size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected Perception asset size",
        ));
    }
    let mut input = input.take(asset.size + 1);
    let mut output = hull_store::create_private_staging_file(directory, asset.leaf)?;
    let mut sha = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    let checksum: String = sha
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if checksum != asset.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Perception asset digest mismatch",
        ));
    }
    output.sync_all()
}

async fn invoke_driver(
    driver: &Path,
    state: &Path,
    args: &[&OsStr],
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let mut command = Command::new(driver);
    command.creation_flags(CREATE_NO_WINDOW).env_clear().envs(
        ["SystemRoot", "USERPROFILE", "LOCALAPPDATA", "TEMP", "TMP"]
            .into_iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
    );
    command
        .env("CUA_DRIVER_RS_HOME", state)
        .env("CUA_DRIVER_RS_TELEMETRY_ENABLED", "0")
        .env("CUA_DRIVER_RS_UPDATE_CHECK", "0")
        .args(args)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing driver output"))?;
    let (status, (bytes, truncated)) = tokio::time::timeout(timeout, async {
        tokio::try_join!(
            child.wait(),
            crate::bounded_process::read_limited(
                stdout,
                256 * 1024,
                None,
                CancellationToken::new()
            ),
        )
    })
    .await
    .map_err(|_| io::ErrorKind::TimedOut)??;
    if !status.success() || truncated {
        return Err(io::Error::other(format!(
            "Windows Perception driver command failed: {status}"
        )));
    }
    Ok(bytes)
}

async fn extension_status(
    driver: &Path,
    state: &Path,
    self_test: bool,
) -> io::Result<ExtensionStatus> {
    let mut args = ["extension", "status", "cua-perception", "--json"]
        .into_iter()
        .map(OsString::from)
        .collect::<Vec<_>>();
    if self_test {
        args.push("--self-test".into());
    }
    let args = args.iter().map(OsString::as_os_str).collect::<Vec<_>>();
    let output = invoke_driver(driver, state, &args, Duration::from_secs(45)).await?;
    serde_json::from_slice(&output).map_err(io::Error::other)
}

fn is_qualified(status: ExtensionStatus) -> bool {
    status.installed
        && status.healthy
        && status.active_version.as_deref() == Some(VERSION)
        && status.trust.as_deref() == Some("publisher-verified")
}
