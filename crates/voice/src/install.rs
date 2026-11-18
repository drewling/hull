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
mod tests {
    use super::*;
    use bzip2::{Compression, write::BzEncoder};
    use futures_util::stream::poll_fn;
    use std::io;
    use std::{
        sync::Arc,
        task::{Context, Poll},
    };
    use tar::{Builder, Header};
    use tokio::sync::Notify;

    fn fixture_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = BzEncoder::new(Vec::new(), Compression::fast());
        let mut builder = Builder::new(encoder);
        for (name, contents) in files {
            let path = format!("{MODEL_ARCHIVE_DIRECTORY}/{name}");
            let mut header = Header::new_gnu();
            header.set_size(u64::try_from(contents.len()).expect("fixture size fits u64"));
            header.set_mode(0o600);
            header.set_cksum();
            builder
                .append_data(&mut header, path, *contents)
                .expect("append fixture entry");
        }
        builder
            .into_inner()
            .expect("finish tar archive")
            .finish()
            .expect("finish bzip archive")
    }

    #[test]
    fn checksum_failure_precedes_archive_extraction() {
        let directory = tempfile::tempdir().expect("temp dir");
        let archive_path = directory.path().join("model.tar.bz2");
        fs::write(&archive_path, b"untrusted bytes").expect("write archive");
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).expect("create staging");

        assert!(matches!(
            extract_archive(
                &archive_path,
                &staging,
                MODEL_ARCHIVE_SHA256,
                MODEL_ARCHIVE_BYTES,
                &CancellationToken::new(),
            ),
            Err(VoiceError::ChecksumMismatch)
        ));
        assert_eq!(fs::read_dir(staging).expect("read staging").count(), 0);
    }

    #[test]
    fn extracts_only_complete_allowlisted_model_files() {
        let directory = tempfile::tempdir().expect("temp dir");
        let archive_path = directory.path().join("model.tar.bz2");
        let archive = fixture_archive(&[
            (MODEL_FILES[0], b"encoder"),
            (MODEL_FILES[1], b"decoder"),
            (MODEL_FILES[2], b"joiner"),
            (MODEL_FILES[3], b"tokens"),
            ("extra.txt", b"ignored"),
        ]);
        fs::write(&archive_path, archive).expect("write archive");
        let digest = digest_hex(Sha256::digest(
            fs::read(&archive_path).expect("read archive"),
        ));
        let size = fs::metadata(&archive_path).expect("archive metadata").len();
        let staging = directory.path().join("staging");
        fs::create_dir(&staging).expect("create staging");

        extract_archive(
            &archive_path,
            &staging,
            &digest,
            size,
            &CancellationToken::new(),
        )
        .expect("extract model fixture");
        assert!(model_files_are_complete(&staging));
        assert!(!staging.join("extra.txt").exists());
    }

    #[tokio::test]
    async fn download_progress_is_cumulative_across_chunks() {
        let (progress, mut seen) = watch::channel(InstallPhase::Downloading { bytes: 0 });
        let chunks =
            futures_util::stream::iter([Ok::<_, VoiceError>(vec![0_u8; 3]), Ok(vec![0_u8; 4])]);
        let mut stream = std::pin::pin!(with_progress(chunks, Some(&progress), 10));

        stream.next().await.expect("first chunk").expect("ok");
        assert_eq!(
            *seen.borrow_and_update(),
            InstallPhase::Downloading { bytes: 3 }
        );
        stream.next().await.expect("second chunk").expect("ok");
        assert_eq!(
            *seen.borrow_and_update(),
            InstallPhase::Downloading { bytes: 7 }
        );
    }

    #[tokio::test]
    async fn download_progress_never_passes_the_pinned_total() {
        let (progress, mut seen) = watch::channel(InstallPhase::Downloading { bytes: 0 });
        let chunks =
            futures_util::stream::iter([Ok::<_, VoiceError>(vec![0_u8; 4]), Ok(vec![0_u8; 4])]);
        let mut stream = std::pin::pin!(with_progress(chunks, Some(&progress), 5));

        stream.next().await.expect("first chunk").expect("ok");
        assert_eq!(
            *seen.borrow_and_update(),
            InstallPhase::Downloading { bytes: 4 }
        );
        stream.next().await.expect("oversized chunk").expect("ok");
        assert_eq!(
            *seen.borrow_and_update(),
            InstallPhase::Downloading { bytes: 5 },
            "an oversized chunk is rejected later, so progress stops at the total"
        );
    }

    #[tokio::test]
    async fn complete_local_model_is_kept_without_a_network_request() {
        let artifact_root = tempfile::tempdir().expect("artifact root");
        let model = artifact_root
            .path()
            .join(VOICE_DIRECTORY)
            .join(MODEL_DIRECTORY);
        fs::create_dir_all(&model).expect("create model directory");
        for name in MODEL_FILES {
            fs::write(model.join(name), b"existing model data").expect("write model file");
        }

        let installed = install_voice_model(artifact_root.path(), CancellationToken::new(), None)
            .await
            .expect("reuse installed model");

        assert!(!installed);
        assert_eq!(
            fs::read(model.join(MODEL_FILES[0])).expect("read existing file"),
            b"existing model data"
        );
    }

    fn write_model(directory: &Path, names: &[&str], content: &[u8]) {
        fs::create_dir_all(directory).expect("create model directory");
        for name in names {
            fs::write(directory.join(name), content).expect("write model file");
        }
    }

    #[test]
    fn verified_model_replaces_an_incomplete_managed_one() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES[..1], b"old");
        fs::write(destination.join("NOTICE.txt"), ATTRIBUTION).expect("Hull's own notice");
        assert!(promote_verified_model(&staging, &destination, root.path()).expect("promote"));
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[1])).expect("new file"),
            b"new"
        );
        let leftovers = fs::read_dir(root.path()).expect("read root").count();
        assert_eq!(leftovers, 1, "the old incomplete files are gone");
    }

    #[test]
    fn a_model_another_installer_completed_is_never_replaced() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES, b"theirs");
        // Straight into the aside-and-inspect step, as if the directory completed after our check.
        assert!(!replace_incomplete_model(&staging, &destination, root.path()).expect("replace"));
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("kept"),
            b"theirs"
        );
        assert!(staging.exists(), "our verified copy is left for cleanup");
    }

    #[test]
    fn unmanaged_files_symlinks_and_plain_files_are_left_alone() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES[..1], b"old");
        fs::write(destination.join("mine.txt"), b"keep").expect("write extra file");
        assert!(matches!(
            promote_verified_model(&staging, &destination, root.path()),
            Err(VoiceError::IncompleteInstallation)
        ));
        assert_eq!(
            fs::read(destination.join("mine.txt")).expect("extra file"),
            b"keep"
        );
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
            b"old"
        );

        let elsewhere = root.path().join("elsewhere");
        write_model(&elsewhere, &MODEL_FILES[..1], b"external");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).expect("create symlink");
        assert!(matches!(
            promote_verified_model(&staging, &link, root.path()),
            Err(VoiceError::IncompleteInstallation)
        ));
        assert_eq!(
            fs::read(elsewhere.join(MODEL_FILES[0])).expect("external"),
            b"external"
        );

        let file = root.path().join("file");
        fs::write(&file, b"not a directory").expect("write plain file");
        assert!(matches!(
            promote_verified_model(&staging, &file, root.path()),
            Err(VoiceError::IncompleteInstallation)
        ));
    }

    #[test]
    fn an_unreadable_model_directory_is_an_error_and_loses_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES[..2], b"old");
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o300))
            .expect("make the directory unreadable");
        let result = promote_verified_model(&staging, &destination, root.path());
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
            .expect("restore permissions");
        assert!(matches!(result, Err(VoiceError::Io(_))), "{result:?}");
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
            b"old"
        );
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[1])).expect("old file"),
            b"old"
        );
        assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 2);
        assert!(
            staging.exists(),
            "the verified copy is not consumed on failure"
        );
    }

    #[test]
    fn a_directory_that_turns_unreadable_after_the_move_is_put_back_untouched() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES[..2], b"old");
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o300))
            .expect("make the directory unreadable");
        // Straight into the aside-and-inspect step: the pre-checks would have refused earlier.
        let result = replace_incomplete_model(&staging, &destination, root.path());
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
            .expect("restore permissions");
        assert!(matches!(result, Err(VoiceError::Io(_))), "{result:?}");
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("old file"),
            b"old"
        );
        assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 2);
        assert!(staging.exists());
    }

    #[test]
    fn a_link_swapped_in_after_the_checks_is_never_followed_or_replaced() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        let elsewhere = root.path().join("elsewhere");
        write_model(&elsewhere, &MODEL_FILES[..2], b"external");
        std::os::unix::fs::symlink(&elsewhere, &destination).expect("create symlink");
        // Inspection never follows a link, so a link at the inspected path is foreign.
        assert_eq!(
            inspect_model(&destination).expect("inspect"),
            ModelState::Foreign
        );
        // Straight into the aside-and-inspect step, as if a link took the place of a plain
        // directory after the checks. Whatever stops it (the move onto our placeholder directory
        // is refused for a link), the link stays where it was and its target is untouched.
        assert!(replace_incomplete_model(&staging, &destination, root.path()).is_err());
        assert!(
            fs::symlink_metadata(&destination)
                .expect("restored")
                .file_type()
                .is_symlink(),
            "the link is back where it was"
        );
        assert_eq!(
            fs::read(elsewhere.join(MODEL_FILES[0])).expect("external"),
            b"external"
        );
        assert_eq!(
            fs::read(elsewhere.join(MODEL_FILES[1])).expect("external"),
            b"external"
        );
        assert!(staging.exists());
        assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 3);
    }

    #[test]
    fn a_failed_restore_keeps_the_data_and_names_where_it_is() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
        write_model(&aside, &MODEL_FILES[..1], b"mine");
        fs::write(aside.join("notes.txt"), b"keep").expect("write extra file");
        // Something new now occupies the place, so the folder cannot go back.
        write_model(&destination, &MODEL_FILES, b"theirs");
        match restore_aside(&aside, &destination) {
            Err(VoiceError::FolderKept(kept)) => assert_eq!(kept, aside),
            other => panic!("expected the kept location, got {other:?}"),
        }
        assert_eq!(
            fs::read(aside.join("notes.txt")).expect("kept file"),
            b"keep"
        );
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("theirs"),
            b"theirs"
        );
    }

    #[test]
    fn a_competitor_that_completes_first_wins_and_only_the_verified_leftover_is_dropped() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
        let missing_staging = root.path().join("staging");
        write_model(&aside, &MODEL_FILES[..2], b"old");
        write_model(&destination, &MODEL_FILES, b"theirs");
        assert!(!settle_replacement(&missing_staging, &destination, &aside).expect("settle"));
        assert!(!aside.exists(), "the verified incomplete leftover is gone");
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[3])).expect("theirs"),
            b"theirs"
        );
    }

    #[test]
    fn a_failed_promotion_puts_the_old_directory_back_or_says_where_it_is() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (aside, destination) = (root.path().join("aside"), root.path().join("model"));
        let missing_staging = root.path().join("staging");
        write_model(&aside, &MODEL_FILES[..2], b"old");
        // No competitor and no verified copy: the old directory returns and the failure is reported.
        assert!(matches!(
            settle_replacement(&missing_staging, &destination, &aside),
            Err(VoiceError::Io(_))
        ));
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("restored"),
            b"old"
        );
        assert!(!aside.exists());

        // The place is taken by something that is not a complete model: nothing is deleted and
        // the kept location is reported instead of a plain error.
        let aside = root.path().join("aside2");
        write_model(&aside, &MODEL_FILES[..2], b"old");
        fs::write(destination.join("theirs.txt"), b"x").expect("occupy the place");
        let result = settle_replacement(&missing_staging, &destination, &aside);
        assert!(
            matches!(result, Err(VoiceError::FolderKept(_))),
            "{result:?}"
        );
        assert_eq!(fs::read(aside.join(MODEL_FILES[0])).expect("kept"), b"old");
    }

    #[test]
    fn model_named_files_without_hulls_notice_are_never_replaced() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        // Same names as Hull's files, but nothing shows Hull wrote them: the person's own.
        write_model(&destination, &MODEL_FILES[..1], b"mine");
        assert_eq!(
            inspect_model(&destination).expect("inspect"),
            ModelState::Foreign
        );
        fs::write(destination.join("NOTICE.txt"), b"someone else's notice").expect("write notice");
        assert_eq!(
            inspect_model(&destination).expect("inspect"),
            ModelState::Foreign
        );
        assert!(matches!(
            promote_verified_model(&staging, &destination, root.path()),
            Err(VoiceError::IncompleteInstallation)
        ));
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[0])).expect("kept"),
            b"mine"
        );
    }

    #[test]
    fn a_directory_that_looks_incomplete_only_by_name_is_not_replaced() {
        let root = tempfile::tempdir().expect("temporary directory");
        let (staging, destination) = (root.path().join("staging"), root.path().join("model"));
        write_model(&staging, &MODEL_FILES, b"new");
        write_model(&destination, &MODEL_FILES[1..], b"old");
        fs::create_dir(destination.join(MODEL_FILES[0])).expect("directory with a model name");
        assert_eq!(
            inspect_model(&destination).expect("inspect"),
            ModelState::Foreign
        );
        assert!(matches!(
            promote_verified_model(&staging, &destination, root.path()),
            Err(VoiceError::IncompleteInstallation)
        ));
        assert!(destination.join(MODEL_FILES[0]).is_dir());
        assert_eq!(
            fs::read(destination.join(MODEL_FILES[1])).expect("old file"),
            b"old"
        );
    }

    #[tokio::test]
    async fn canceled_download_removes_partial_archive() {
        let directory = tempfile::tempdir().expect("artifact root");
        let archive = NamedTempFile::new_in(directory.path()).expect("partial archive");
        let archive_path = archive.path().to_path_buf();
        let cancellation = CancellationToken::new();
        let waiting_for_stream = Arc::new(Notify::new());
        let task_cancellation = cancellation.clone();
        let task_waiting = waiting_for_stream.clone();

        let install = tokio::spawn(async move {
            let mut output = tokio::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(archive.path())
                .await
                .expect("open partial archive");
            let mut sent_chunk = false;
            let stream = poll_fn(move |_context: &mut Context<'_>| {
                if sent_chunk {
                    task_waiting.notify_one();
                    Poll::Pending
                } else {
                    sent_chunk = true;
                    Poll::Ready(Some(Ok::<_, VoiceError>(b"partial".to_vec())))
                }
            });
            let result = write_archive_stream(
                stream,
                &mut output,
                &task_cancellation,
                100,
                "not-the-partial-hash",
            )
            .await;
            drop(output);
            drop(archive);
            result
        });

        waiting_for_stream.notified().await;
        cancellation.cancel();
        assert!(matches!(
            install.await.expect("installer task"),
            Err(VoiceError::Cancelled)
        ));
        assert!(!archive_path.exists());
    }

    #[tokio::test]
    async fn canceled_blocking_extraction_removes_staging_directory() {
        struct CancelAfterFirstRead(CancellationToken, bool);

        impl Read for CancelAfterFirstRead {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.1 {
                    return Ok(0);
                }
                self.1 = true;
                let count = buffer.len().min(8);
                buffer[..count].fill(b'x');
                self.0.cancel();
                Ok(count)
            }
        }

        let directory = tempfile::tempdir().expect("artifact root");
        let staging = TempDir::new_in(directory.path()).expect("staging directory");
        let staging_path = staging.path().to_path_buf();
        let cancellation = CancellationToken::new();
        let worker_cancellation = cancellation.clone();

        let (result, worker_staging_path) = tokio::task::spawn_blocking(move || {
            let staging_path = staging.path().to_path_buf();
            let result = (|| {
                let mut output = File::create(staging.path().join("encoder.int8.onnx"))?;
                copy_cancellable(
                    &mut CancelAfterFirstRead(worker_cancellation, false),
                    &mut output,
                    &cancellation,
                )?;
                Ok::<(), VoiceError>(())
            })();
            drop(staging);
            (result, staging_path)
        })
        .await
        .expect("extraction worker");

        assert!(matches!(result, Err(VoiceError::Cancelled)));
        assert_eq!(worker_staging_path, staging_path);
        assert!(!staging_path.exists());
    }

    #[tokio::test]
    async fn canceled_staging_worker_drops_its_tempdir() {
        let directory = tempfile::tempdir().expect("artifact root");
        let archive_path = directory.path().join("partial.tar.bz2");
        fs::write(&archive_path, b"partial archive").expect("write archive");
        let staging = TempDir::new_in(directory.path()).expect("staging directory");
        let staging_path = staging.path().to_path_buf();
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let result = extract_to_staging(
            archive_path,
            staging,
            cancellation,
            MODEL_ARCHIVE_SHA256,
            MODEL_ARCHIVE_BYTES,
        )
        .await;

        assert!(matches!(result, Err(VoiceError::Cancelled)));
        assert!(!staging_path.exists());
    }
}
