//! Explicit, checksum-verified installation of the local Parakeet voice model.

use bzip2::read::BzDecoder;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tar::Archive;
use tempfile::{NamedTempFile, TempDir};
use thiserror::Error;
use tokio::io::AsyncWriteExt;

const MODEL_ARCHIVE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
const MODEL_ARCHIVE_DIRECTORY: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
const MODEL_ARCHIVE_BYTES: u64 = 487_170_055;
const MODEL_ARCHIVE_SHA256: &str =
    "5793d0fd397c5778d2cf2126994d58e9d56b1be7c04d13c7a15bb1b4eafb16bf";
const VOICE_DIRECTORY: &str = "voice";
const MODEL_DIRECTORY: &str = "parakeet-v3-int8";
const MODEL_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
const ATTRIBUTION: &str = "Parakeet TDT 0.6B v3 int8 by NVIDIA. Licensed under CC BY 4.0.\nSource: https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3\nLicense: https://creativecommons.org/licenses/by/4.0/\n";

#[derive(Debug, Error)]
pub enum VoiceModelInstallError {
    #[error("voice model download failed: {0}")]
    Download(#[from] reqwest::Error),
    #[error("voice model installation I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("the downloaded voice model archive did not match its published size or SHA-256")]
    ChecksumMismatch,
    #[error("the voice model archive is incomplete or has an unsupported layout")]
    InvalidArchive,
    #[error("the existing voice model installation is incomplete; remove it before reinstalling")]
    IncompleteInstallation,
    #[error("voice model installer worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
}

/// Installs the pinned local model under the same artifact root used by Runtime.
///
/// This network operation is called only by the explicit `hull voice install` command.
/// It never accesses the microphone. An existing complete model is left untouched.
///
/// # Errors
/// Returns an error if downloading, checksum validation, safe extraction, or promotion fails.
pub async fn install_voice_model(artifact_root: &Path) -> Result<bool, VoiceModelInstallError> {
    let voice_root = artifact_root.join(VOICE_DIRECTORY);
    let destination = voice_root.join(MODEL_DIRECTORY);
    if destination.exists() {
        return model_files_are_complete(&destination)
            .then_some(false)
            .ok_or(VoiceModelInstallError::IncompleteInstallation);
    }
    fs::create_dir_all(&voice_root)?;

    let archive = NamedTempFile::new_in(&voice_root)?;
    let archive_path = archive.path().to_path_buf();
    let response = reqwest::Client::new()
        .get(MODEL_ARCHIVE_URL)
        .send()
        .await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|length| length != MODEL_ARCHIVE_BYTES)
    {
        return Err(VoiceModelInstallError::ChecksumMismatch);
    }

    let mut output = tokio::fs::File::create(&archive_path).await?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut size = 0_u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        size = size
            .checked_add(
                u64::try_from(chunk.len()).map_err(|_| VoiceModelInstallError::ChecksumMismatch)?,
            )
            .ok_or(VoiceModelInstallError::ChecksumMismatch)?;
        if size > MODEL_ARCHIVE_BYTES {
            return Err(VoiceModelInstallError::ChecksumMismatch);
        }
        hasher.update(&chunk);
        output.write_all(&chunk).await?;
    }
    output.flush().await?;
    output.sync_all().await?;
    drop(output);

    if size != MODEL_ARCHIVE_BYTES || digest_hex(hasher.finalize()) != MODEL_ARCHIVE_SHA256 {
        return Err(VoiceModelInstallError::ChecksumMismatch);
    }

    let staging = TempDir::new_in(&voice_root)?;
    let archive_for_worker = archive_path.clone();
    let staging_path = staging.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        extract_archive(
            &archive_for_worker,
            &staging_path,
            MODEL_ARCHIVE_SHA256,
            MODEL_ARCHIVE_BYTES,
        )
    })
    .await??;
    if !model_files_are_complete(staging.path()) {
        return Err(VoiceModelInstallError::InvalidArchive);
    }
    fs::write(staging.path().join("NOTICE.txt"), ATTRIBUTION)?;
    fs::rename(staging.path(), &destination)?;
    Ok(true)
}

fn model_files_are_complete(directory: &Path) -> bool {
    MODEL_FILES.iter().all(|name| {
        fs::metadata(directory.join(name))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

fn extract_archive(
    archive_path: &Path,
    destination: &Path,
    expected_digest: &str,
    expected_size: u64,
) -> Result<(), VoiceModelInstallError> {
    verify_archive_digest(archive_path, expected_digest, expected_size)?;
    let archive_file = File::open(archive_path)?;
    let mut archive = Archive::new(BzDecoder::new(archive_file));
    let entries = archive
        .entries()
        .map_err(|_| VoiceModelInstallError::InvalidArchive)?;
    let mut found = [false; MODEL_FILES.len()];

    for entry in entries {
        let mut entry = entry.map_err(|_| VoiceModelInstallError::InvalidArchive)?;
        let path = entry
            .path()
            .map_err(|_| VoiceModelInstallError::InvalidArchive)?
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
        let Some(index) = MODEL_FILES.iter().position(|expected| name == *expected) else {
            continue;
        };
        if !entry.header().entry_type().is_file() || found[index] {
            return Err(VoiceModelInstallError::InvalidArchive);
        }

        let output_path: PathBuf = destination.join(MODEL_FILES[index]);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output_path)?;
        let copied = io::copy(&mut entry, &mut output)?;
        if copied == 0 {
            return Err(VoiceModelInstallError::InvalidArchive);
        }
        output.flush()?;
        output.sync_all()?;
        found[index] = true;
    }
    if found.iter().all(|found| *found) {
        Ok(())
    } else {
        Err(VoiceModelInstallError::InvalidArchive)
    }
}

fn verify_archive_digest(
    archive_path: &Path,
    expected_digest: &str,
    expected_size: u64,
) -> Result<(), VoiceModelInstallError> {
    let mut file = File::open(archive_path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    let mut size = 0_u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        size = size
            .checked_add(
                u64::try_from(count).map_err(|_| VoiceModelInstallError::ChecksumMismatch)?,
            )
            .ok_or(VoiceModelInstallError::ChecksumMismatch)?;
        if size > expected_size {
            return Err(VoiceModelInstallError::ChecksumMismatch);
        }
        hasher.update(&buffer[..count]);
    }
    if size == expected_size && digest_hex(hasher.finalize()) == expected_digest {
        Ok(())
    } else {
        Err(VoiceModelInstallError::ChecksumMismatch)
    }
}

fn digest_hex(digest: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(digest.as_ref().len() * 2);
    for byte in digest.as_ref() {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use bzip2::{Compression, write::BzEncoder};
    use tar::{Builder, Header};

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
            ),
            Err(VoiceModelInstallError::ChecksumMismatch)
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

        extract_archive(&archive_path, &staging, &digest, size).expect("extract model fixture");
        assert!(model_files_are_complete(&staging));
        assert!(!staging.join("extra.txt").exists());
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

        let installed = install_voice_model(artifact_root.path())
            .await
            .expect("reuse installed model");

        assert!(!installed);
        assert_eq!(
            fs::read(model.join(MODEL_FILES[0])).expect("read existing file"),
            b"existing model data"
        );
    }
}
