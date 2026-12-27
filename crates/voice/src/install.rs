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
/// Size in bytes of the pinned model archive, the download progress total.
pub const MODEL_DOWNLOAD_BYTES: u64 = 488_140_948;
const MODEL_ARCHIVE_SHA256: &str =
    "45894326b0394a80b928be7f80dad937e94275acd0ebbd8de356c95f4d539f9d";
const VOICE_DIRECTORY: &str = "voice";
const MODEL_DIRECTORY: &str = "parakeet-v3-int8";
pub(crate) const MODEL_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
/// The encoder's weights, which the pinned archive stores beside it. A model installed from the
/// earlier archive holds them inside the encoder, so it is complete without this file.
const ENCODER_WEIGHTS: &str = "encoder.int8.weights";
const WEIGHTED_MODEL_MARKER: &str = ".hull-encoder-weights";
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
    /// Everything after the download: the archive is unpacked and moved into place. Neither step
    /// reports progress, so show this as indeterminate.
    Verifying,
}

/// Installs the pinned local model under the app's artifact root.
///
/// This network operation runs only on an explicit user action (`hull voice install` or the Voice
/// settings page), never automatically. It never accesses the microphone. An existing complete model
/// is left untouched; anything else in its place is replaced only after the new one is downloaded
/// and verified. `progress` receives each `InstallPhase` as the install moves through it.
///
/// # Errors
/// Returns an error if downloading, checksum validation, safe extraction, or promotion fails,
/// or if the supplied cancellation token is canceled.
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
    if model_files_are_complete(&destination) {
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
        .is_some_and(|length| length != MODEL_DOWNLOAD_BYTES)
    {
        return Err(VoiceError::ChecksumMismatch);
    }

    let mut output = tokio::fs::File::create(&archive_path).await?;
    let stream = with_progress(response.bytes_stream(), progress, MODEL_DOWNLOAD_BYTES);
    write_archive_stream(
        stream,
        &mut output,
        &cancellation,
        MODEL_DOWNLOAD_BYTES,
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
    let staging = extract_to_staging(archive_path, staging, cancellation.clone()).await?;
    if cancellation.is_cancelled() {
        return Err(VoiceError::Cancelled);
    }
    promote_verified_model(staging.path(), &destination, &voice_root)?;
    Ok(true)
}

/// Moves whatever is where the model belongs aside and renames the verified one into its place.
/// The old one is deleted only once the new one is there, and put back if it cannot get there.
fn promote_verified_model(
    staging: &Path,
    destination: &Path,
    voice_root: &Path,
) -> Result<(), VoiceError> {
    // Kept, not a `TempDir` that deletes itself: no early return may delete the old folder.
    let aside = TempDir::new_in(voice_root)?.keep();
    let old = aside.join(MODEL_DIRECTORY);
    let moved = match fs::rename(destination, &old) {
        Ok(()) => fs::rename(staging, destination)
            .or_else(|error| fs::rename(&old, destination).and(Err(error))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(staging, destination),
        Err(error) => Err(error),
    };
    if moved.is_ok() {
        fs::remove_dir_all(&aside).ok(); // a leftover only costs disk space
    } else {
        fs::remove_dir(&aside).ok(); // refuses to remove a folder that still holds the old model
    }
    Ok(moved?)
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
    fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir())
        && MODEL_FILES.iter().all(|name| {
            fs::symlink_metadata(directory.join(name))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
        })
        && (!directory.join(WEIGHTED_MODEL_MARKER).exists()
            || fs::symlink_metadata(directory.join(ENCODER_WEIGHTS))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0))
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
) -> Result<TempDir, VoiceError> {
    tokio::task::spawn_blocking(move || {
        extract_archive(&archive_path, staging.path(), &cancellation)?;
        if !model_files_are_complete(staging.path()) {
            return Err(VoiceError::InvalidArchive);
        }
        fs::write(staging.path().join("NOTICE.txt"), ATTRIBUTION)?;
        fs::write(staging.path().join(WEIGHTED_MODEL_MARKER), [])?;
        Ok(staging)
    })
    .await?
}

fn extract_archive(
    archive_path: &Path,
    destination: &Path,
    cancellation: &CancellationToken,
) -> Result<(), VoiceError> {
    let archive_file = File::open(archive_path)?;
    let mut archive = Archive::new(BzDecoder::new(archive_file));
    let entries = archive.entries().map_err(|_| VoiceError::InvalidArchive)?;
    let wanted = || MODEL_FILES.into_iter().chain([ENCODER_WEIGHTS]);
    let mut found: Vec<&str> = Vec::with_capacity(wanted().count());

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
        let Some(output_name) = wanted().find(|expected| name == *expected) else {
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
    if wanted().all(|expected| found.contains(&expected)) {
        Ok(())
    } else {
        Err(VoiceError::InvalidArchive)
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
