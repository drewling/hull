use std::{io::Seek as _, path::Path};

use hull_core::ContentHash;

use tokio::sync::watch;

use super::{
    AvailableUpdate, DOWNLOAD_TIMEOUT, DownloadProgress, UpdateError, UpdatePlatform, client,
    download_archive_to, download_prefix, io_error, verify_windows_release,
    windows_archive::{extract_archive, verify_executable_checksums},
    windows_manifest::publisher_pin,
};

/// A verified Windows payload in a private directory on the installation volume.
/// Dropping it removes the payload without changing the active installation.
pub struct StagedWindowsUpdate {
    payload: tempfile::TempDir,
    _root: hull_store::DataRootGuard,
    candidate_hash: ContentHash,
}

impl StagedWindowsUpdate {
    /// The directory containing the verified Windows executables and support files.
    pub fn payload(&self) -> &Path {
        self.payload.path()
    }

    /// The signed release's checked hash for the replacement desktop executable.
    pub fn candidate_hash(&self) -> &ContentHash {
        &self.candidate_hash
    }
}

/// Downloads and stages a Windows release using the publisher pin compiled into Hull.
/// `install_root` is the private directory that will own the installation transaction.
///
/// # Errors
/// Returns an error if the publisher pin, signature, checksum, or archive layout fails
/// verification, or if the staging directory cannot be prepared safely.
pub async fn stage_windows_update(
    update: &AvailableUpdate,
    install_root: &Path,
    progress: &watch::Sender<DownloadProgress>,
) -> Result<StagedWindowsUpdate, UpdateError> {
    let pin = option_env!("HULL_WINDOWS_UPDATE_PUBLIC_KEY").ok_or(UpdateError::Response(
        "this build has no Windows update publisher pin",
    ))?;
    let base = format!("{}{}/", download_prefix(), update.version);
    stage_with_publisher(
        &client()?,
        update,
        install_root,
        progress,
        &base,
        &publisher_pin(pin)?,
    )
    .await
}

pub(super) async fn stage_with_publisher(
    client: &reqwest::Client,
    update: &AvailableUpdate,
    install_root: &Path,
    progress: &watch::Sender<DownloadProgress>,
    base: &str,
    pin: &[u8; 32],
) -> Result<StagedWindowsUpdate, UpdateError> {
    if update.platform != UpdatePlatform::WindowsX64 {
        return Err(UpdateError::UnsupportedPlatform);
    }
    let install_root = std::path::absolute(install_root)
        .map_err(io_error("resolve update folder", install_root))?;
    let install_root = install_root.as_path();
    let manifest = verify_windows_release(client, update, base, pin).await?;
    let root = hull_store::prepare_data_root(install_root)
        .map_err(io_error("prepare update folder", install_root))?;
    root.verify_private()
        .map_err(io_error("verify private update folder", install_root))?;
    let mut archive = tempfile::tempfile_in(install_root)
        .map_err(io_error("create update archive in", install_root))?;
    let actual = tokio::time::timeout(
        DOWNLOAD_TIMEOUT,
        download_archive_to(
            client,
            &update.archive_url,
            &mut archive,
            install_root,
            progress,
            Some(manifest.archive_bytes),
        ),
    )
    .await
    .map_err(|_| UpdateError::Response("the download timed out"))??;
    if actual != manifest.sha256.as_str() {
        return Err(UpdateError::ChecksumMismatch);
    }
    archive
        .rewind()
        .map_err(io_error("rewind update archive", install_root))?;
    let payload = tempfile::Builder::new()
        .prefix("update-extract-")
        .tempdir_in(install_root)
        .map_err(io_error("create staged update in", install_root))?;
    tokio::task::spawn_blocking(move || {
        extract_archive(archive, payload.path())?;
        let candidate_hash = verify_executable_checksums(payload.path())?;
        Ok(StagedWindowsUpdate {
            payload,
            _root: root,
            candidate_hash,
        })
    })
    .await
    .map_err(|_| UpdateError::Response("the Windows staging worker stopped"))?
}
