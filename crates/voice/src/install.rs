//! Explicit, checksum-verified installation of the local Parakeet voice model.

use crate::VoiceError;

use bzip2::read::BzDecoder;
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tar::Archive;
use tempfile::{NamedTempFile, TempDir};
use tokio::{io::AsyncWriteExt, sync::watch};
use tokio_util::sync::CancellationToken;

const MODEL_ARCHIVE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
const MODEL_ARCHIVE_DIRECTORY: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
const MODEL_ARCHIVE_BYTES: u64 = 487_211_443;
const MODEL_ARCHIVE_SHA256: &str =
    "1495e91b59d7fc53ddca91f3431758ec99f8fa253fdb0e1e851be0f72b14b0f9";
const VOICE_DIRECTORY: &str = "voice";
const MODEL_DIRECTORY: &str = "parakeet-v3-int8";
pub(crate) const MODEL_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
const ATTRIBUTION: &str = "Parakeet TDT 0.6B v3 int8 by NVIDIA. Licensed under CC BY 4.0.\nSource: https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3\nLicense: https://creativecommons.org/licenses/by/4.0/\n";

/// Where the model lives under the app's artifact root.
#[must_use]
pub fn model_directory(artifact_root: &Path) -> PathBuf {
    artifact_root.join(VOICE_DIRECTORY).join(MODEL_DIRECTORY)
}

/// Whether every model file is present, without loading the model.
#[must_use]
pub fn model_installed(artifact_root: &Path) -> bool {
    model_files_are_complete(&model_directory(artifact_root))
}

/// Where an install is, for a caller that shows it. Only the download has a measurable amount.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallPhase {
    /// Archive bytes received so far, never more than the pinned archive size.
    Downloading { bytes: u64 },
    /// Everything after the download: the saved archive is hashed again, unpacked and moved into
    /// place. None of those steps reports progress, so show this as indeterminate.
    Verifying,
}

/// Size in bytes of the pinned model archive: the total that `InstallPhase::Downloading` counts toward.
pub const MODEL_DOWNLOAD_BYTES: u64 = MODEL_ARCHIVE_BYTES;

/// Installs the pinned local model under the app's artifact root.
///
/// This network operation runs only on an explicit user action (`hull voice install` or the Voice
/// settings page), never automatically. It never accesses the microphone. An existing complete model
/// is left untouched; an incomplete Hull-managed one is replaced only after the new one is
/// downloaded and verified. `progress` receives each `InstallPhase` as the install moves through it.
///
/// # Errors
/// Returns an error if downloading, checksum validation, safe extraction, or promotion fails,
/// if the supplied cancellation token is canceled, or (`IncompleteInstallation`) if the model
/// location is a symlink, a plain file or a folder Hull cannot confirm it wrote; those are left as is.
pub async fn install_voice_model(
    artifact_root: &Path,
    cancellation: CancellationToken,
    progress: Option<&watch::Sender<InstallPhase>>,
) -> Result<bool, VoiceError> {
    if cancellation.is_cancelled() {
        return Err(VoiceError::Cancelled);
    }
    let voice_root = artifact_root.join(VOICE_DIRECTORY);
    let destination = model_directory(artifact_root);
    if model_already_installed(&destination)? {
        return Ok(false);
    }
    fs::create_dir_all(&voice_root)?;

    let archive = NamedTempFile::new_in(&voice_root)?;
    let archive_path = archive.path().to_path_buf();
    let response = tokio::select! {
        () = cancellation.cancelled() => return Err(VoiceError::Cancelled),
        response = reqwest::Client::new().get(MODEL_ARCHIVE_URL).send() => response?,
    }
    .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length != MODEL_ARCHIVE_BYTES)
    {
        return Err(VoiceError::ChecksumMismatch);
    }

    let mut output = tokio::fs::File::create(&archive_path).await?;
    let stream = with_progress(response.bytes_stream(), progress, MODEL_ARCHIVE_BYTES);
    write_archive_stream(
        stream,
        &mut output,
        &cancellation,
        MODEL_ARCHIVE_BYTES,
        MODEL_ARCHIVE_SHA256,
    )
    .await?;
    output.flush().await?;
    output.sync_all().await?;
    drop(output);
    if let Some(progress) = progress {
        progress.send_replace(InstallPhase::Verifying);
    }

    let staging = TempDir::new_in(&voice_root)?;
    let staging = extract_to_staging(
        archive_path,
        staging,
        cancellation.clone(),
        MODEL_ARCHIVE_SHA256,
        MODEL_ARCHIVE_BYTES,
    )
    .await?;
    if cancellation.is_cancelled() {
        return Err(VoiceError::Cancelled);
    }
    fs::write(staging.path().join("NOTICE.txt"), ATTRIBUTION)?;
    promote_verified_model(staging.path(), &destination, &voice_root)
}

/// Whether a complete model is already in place. Refuses, before any download, a location Hull
/// must not replace (a link, a plain file or files it did not write).
fn model_already_installed(destination: &Path) -> Result<bool, VoiceError> {
    match fs::symlink_metadata(destination) {
        Ok(metadata) if !metadata.file_type().is_dir() => Err(VoiceError::IncompleteInstallation),
        Ok(_) => match inspect_model(destination)? {
            ModelState::Complete => Ok(true),
            ModelState::Foreign => Err(VoiceError::IncompleteInstallation),
            ModelState::IncompleteManaged => Ok(false),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Puts the verified model in place. Returns whether this call installed it.
fn promote_verified_model(
    staging: &Path,
    destination: &Path,
    voice_root: &Path,
) -> Result<bool, VoiceError> {
    match fs::symlink_metadata(destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::rename(staging, destination)?;
            Ok(true)
        }
        Err(error) => Err(error.into()),
        Ok(metadata) if !metadata.file_type().is_dir() => Err(VoiceError::IncompleteInstallation),
        Ok(_) => match inspect_model(destination)? {
            ModelState::Complete => Ok(false),
            ModelState::Foreign => Err(VoiceError::IncompleteInstallation),
            ModelState::IncompleteManaged => {
                replace_incomplete_model(staging, destination, voice_root)
            }
        },
    }
}

/// What is in a model directory. Anything that cannot be read is an error, never "incomplete".
#[derive(Debug, PartialEq)]
pub enum ModelState {
    Complete,
    /// Missing or empty model files, with Hull's own file names and Hull's own NOTICE.txt (or nothing
    /// at all), so Hull can tell it wrote them and may replace them.
    IncompleteManaged,
    /// Anything else: directories, links, other names, or model-named files with no Hull NOTICE.txt.
    /// Hull cannot show it wrote these, so it never replaces them.
    Foreign,
}

/// The state of the model folder under `artifact_root`, or `None` when there is no folder. A folder
/// that cannot be read counts as `Foreign`, so the card never offers to replace what it cannot see.
pub fn model_state(artifact_root: &Path) -> Option<ModelState> {
    let directory = model_directory(artifact_root);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(ModelState::Foreign),
        Ok(_) => Some(inspect_model(&directory).unwrap_or(ModelState::Foreign)),
    }
}

fn inspect_model(directory: &Path) -> io::Result<ModelState> {
    // A link is never followed: read_dir would otherwise list whatever it points at, so a
    // directory swapped for a link since the last check could look like a managed model.
    if !fs::symlink_metadata(directory)?.file_type().is_dir() {
        return Ok(ModelState::Foreign);
    }
    let (mut entries, mut hull_notice) = (0, false);
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().unwrap_or_default();
        if !(MODEL_FILES.contains(&name) || name == "NOTICE.txt") || !entry.file_type()?.is_file() {
            return Ok(ModelState::Foreign);
        }
        entries += 1;
        if name == "NOTICE.txt" {
            hull_notice = fs::read(entry.path())? == ATTRIBUTION.as_bytes();
        }
    }
    if model_files_are_complete(directory) {
        Ok(ModelState::Complete)
    } else if entries == 0 || hull_notice {
        Ok(ModelState::IncompleteManaged)
    } else {
        Ok(ModelState::Foreign)
    }
}

/// Moves the old directory aside in one atomic step and inspects what actually moved, because
/// another installer may have completed it since the last check. The aside directory is kept, not
/// a temporary that deletes itself, so no early return can delete anything: it is removed only
/// when it is verified to hold nothing but incomplete managed files, and every other outcome
/// (complete, unmanaged, unreadable) moves it straight back.
fn replace_incomplete_model(
    staging: &Path,
    destination: &Path,
    voice_root: &Path,
) -> Result<bool, VoiceError> {
    let aside = TempDir::new_in(voice_root)?.keep();
    if let Err(error) = fs::rename(destination, &aside) {
        fs::remove_dir(&aside).ok(); // only our own empty placeholder
        return Err(error.into());
    }
    let outcome = match inspect_model(&aside) {
        Ok(ModelState::IncompleteManaged) => None,
        Ok(ModelState::Complete) => Some(Ok(false)),
        Ok(ModelState::Foreign) => Some(Err(VoiceError::IncompleteInstallation)),
        Err(error) => Some(Err(error.into())),
    };
    if let Some(result) = outcome {
        restore_aside(&aside, destination)?;
        return result;
    }
    settle_replacement(staging, destination, &aside)
}

/// Last step once the old directory is verified as incomplete managed files only.
fn settle_replacement(
    staging: &Path,
    destination: &Path,
    aside: &Path,
) -> Result<bool, VoiceError> {
    if let Err(error) = fs::rename(staging, destination) {
        if matches!(inspect_model(destination), Ok(ModelState::Complete)) {
            // Another installer finished first. What we moved aside is verified incomplete managed
            // files, so it is safe to drop; if that fails it only costs disk space.
            fs::remove_dir_all(aside).ok();
            return Ok(false);
        }
        restore_aside(aside, destination)?;
        return Err(error.into());
    }
    // Same verified leftover: a failed removal is not an installation failure.
    fs::remove_dir_all(aside).ok();
    Ok(true)
}

/// Puts the moved directory back. If that fails the directory stays where it is, kept, and the
/// error names it, so the caller never reports success or loses the location.
fn restore_aside(aside: &Path, destination: &Path) -> Result<(), VoiceError> {
    fs::rename(aside, destination).map_err(|_| VoiceError::FolderKept(aside.to_path_buf()))
}

/// Reports cumulative bytes as chunks arrive, so the caller can show "N of total". The count never
/// passes `total`: a server that sends more is rejected by the size guard in `write_archive_stream`,
/// which runs after this adapter sees the chunk, so progress must not show an impossible figure first.
fn with_progress<'a, B: AsRef<[u8]>, E: Into<VoiceError>>(
    stream: impl Stream<Item = Result<B, E>> + 'a,
    progress: Option<&'a watch::Sender<InstallPhase>>,
    total: u64,
) -> impl Stream<Item = Result<B, VoiceError>> + 'a {
    let mut downloaded = 0_u64;
    stream.map(move |chunk| {
        let chunk = chunk.map_err(Into::into)?;
        downloaded =
            downloaded.saturating_add(u64::try_from(chunk.as_ref().len()).unwrap_or(u64::MAX));
        if let Some(progress) = progress {
            progress.send_replace(InstallPhase::Downloading {
                bytes: downloaded.min(total),
            });
        }
        Ok(chunk)
    })
}

fn model_files_are_complete(directory: &Path) -> bool {
    MODEL_FILES.iter().all(|name| {
        fs::metadata(directory.join(name))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

async fn write_archive_stream<S, B, E>(
    mut stream: S,
    output: &mut tokio::fs::File,
    cancellation: &CancellationToken,
    expected_size: u64,
    expected_digest: &str,
) -> Result<(), VoiceError>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: Into<VoiceError>,
{
    let mut hasher = Sha256::new();
    let mut size = 0_u64;
    loop {
        let next = tokio::select! {
            () = cancellation.cancelled() => return Err(VoiceError::Cancelled),
            next = stream.next() => next,
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(Into::into)?;
        let bytes = chunk.as_ref();
        size = size
            .checked_add(u64::try_from(bytes.len()).map_err(|_| VoiceError::ChecksumMismatch)?)
            .ok_or(VoiceError::ChecksumMismatch)?;
        if size > expected_size {
            return Err(VoiceError::ChecksumMismatch);
        }
        hasher.update(bytes);
        tokio::select! {
            () = cancellation.cancelled() => return Err(VoiceError::Cancelled),
            result = output.write_all(bytes) => result?,
        }
    }
    if size == expected_size && digest_hex(hasher.finalize()) == expected_digest {
        Ok(())
    } else {
        Err(VoiceError::ChecksumMismatch)
    }
}

async fn extract_to_staging(
    archive_path: PathBuf,
    staging: TempDir,
    cancellation: CancellationToken,
    expected_digest: &str,
    expected_size: u64,
) -> Result<TempDir, VoiceError> {
    let expected_digest = expected_digest.to_owned();
    tokio::task::spawn_blocking(move || {
        extract_archive(
            &archive_path,
            staging.path(),
            &expected_digest,
            expected_size,
            &cancellation,
        )?;
        if !model_files_are_complete(staging.path()) {
            return Err(VoiceError::InvalidArchive);
        }
        fs::write(staging.path().join("NOTICE.txt"), ATTRIBUTION)?;
        Ok(staging)
    })
    .await?
}

fn extract_archive(
    archive_path: &Path,
    destination: &Path,
    expected_digest: &str,
    expected_size: u64,
    cancellation: &CancellationToken,
) -> Result<(), VoiceError> {
    verify_archive_digest(archive_path, expected_digest, expected_size, cancellation)?;
    let archive_file = File::open(archive_path)?;
    let mut archive = Archive::new(BzDecoder::new(archive_file));
    let entries = archive.entries().map_err(|_| VoiceError::InvalidArchive)?;
    let mut found: Vec<&str> = Vec::with_capacity(MODEL_FILES.len());

    for entry in entries {
        if cancellation.is_cancelled() {
            return Err(VoiceError::Cancelled);
        }
        let mut entry = entry.map_err(|_| VoiceError::InvalidArchive)?;
        let path = entry
            .path()
            .map_err(|_| VoiceError::InvalidArchive)?
            .into_owned();
        let mut components = path.components();
        if !matches!(components.next(), Some(Component::Normal(name)) if name == MODEL_ARCHIVE_DIRECTORY)
        {
            continue;
        }
        let Some(Component::Normal(name)) = components.next() else {
            continue;
        };
        if components.next().is_some() {
            continue;
        }
        let Some(&output_name) = MODEL_FILES.iter().find(|expected| name == **expected) else {
            continue;
        };
        if !entry.header().entry_type().is_file() || found.contains(&output_name) {
            return Err(VoiceError::InvalidArchive);
        }

        let output_path: PathBuf = destination.join(output_name);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output_path)?;
        let copied = copy_cancellable(&mut entry, &mut output, cancellation)?;
        if copied == 0 {
            return Err(VoiceError::InvalidArchive);
        }
        output.flush()?;
        output.sync_all()?;
        found.push(output_name);
    }
    if MODEL_FILES.iter().all(|expected| found.contains(expected)) {
        Ok(())
    } else {
        Err(VoiceError::InvalidArchive)
    }
}

fn verify_archive_digest(
    archive_path: &Path,
    expected_digest: &str,
    expected_size: u64,
    cancellation: &CancellationToken,
) -> Result<(), VoiceError> {
    let mut file = File::open(archive_path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    let mut size = 0_u64;
    loop {
        if cancellation.is_cancelled() {
            return Err(VoiceError::Cancelled);
        }
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        size = size
            .checked_add(u64::try_from(count).map_err(|_| VoiceError::ChecksumMismatch)?)
            .ok_or(VoiceError::ChecksumMismatch)?;
        if size > expected_size {
            return Err(VoiceError::ChecksumMismatch);
        }
        let chunk = buffer.get(..count).ok_or(VoiceError::ChecksumMismatch)?;
        hasher.update(chunk);
    }
    if size == expected_size && digest_hex(hasher.finalize()) == expected_digest {
        Ok(())
    } else {
        Err(VoiceError::ChecksumMismatch)
    }
}

fn copy_cancellable(
    reader: &mut impl Read,
    writer: &mut impl Write,
    cancellation: &CancellationToken,
) -> Result<u64, VoiceError> {
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    let mut copied = 0_u64;
    loop {
        if cancellation.is_cancelled() {
            return Err(VoiceError::Cancelled);
        }
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(copied);
        }
        let chunk = buffer.get(..count).ok_or(VoiceError::InvalidArchive)?;
        writer.write_all(chunk)?;
        copied = copied
            .checked_add(u64::try_from(count).map_err(|_| VoiceError::InvalidArchive)?)
            .ok_or(VoiceError::InvalidArchive)?;
    }
}

fn digest_hex(digest: impl AsRef<[u8]>) -> String {
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests;
