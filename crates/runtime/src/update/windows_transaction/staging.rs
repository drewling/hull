//! Stages an authenticated Windows release beside the current installation.

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use hull_core::ContentHash;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

use super::{STAGED, Transaction};
use crate::update::{ARCHIVE_BYTE_LIMIT, UpdateError, UpdatePlatform, Version, io_error};

const MANIFEST: &str = "windows-release.json";
const SIGNATURE: &str = "windows-release.sig";
const MANIFEST_LIMIT: usize = 4096;
const SIGNATURE_BYTES: usize = 64;
const FILES: &[&str] = &[
    "hull-app.exe",
    "hull.exe",
    "cua-driver/cua-driver.exe",
    "cua-driver/cua-driver-uia.exe",
    "cua-driver/cua-cursor-theme.exe",
    "cua-driver/LICENSE",
    "cua-driver/THIRD_PARTY_NOTICES.md",
    "licenses/hound-3.5.1.txt",
    "LICENSE",
    "README.txt",
    "SHA256SUMS.txt",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseManifest {
    schema: u32,
    product: String,
    platform: String,
    version: String,
    archive: String,
    archive_bytes: u64,
    sha256: String,
}

impl Transaction {
    /// Stages a ZIP after authenticating its release manifest with the supplied publisher pin.
    ///
    /// The pin and expected version come from the caller's trusted configuration and discovery.
    /// The manifest, signature, and ZIP in the transaction root are treated as release inputs.
    pub fn stage_signed_release(
        &self,
        expected_tag: &str,
        publisher_key: &[u8; 32],
    ) -> Result<(), UpdateError> {
        self.expect_layout([true, false, false])
            .map_err(io_error("inspect update slots in", &self.root))?;
        if self
            .marker(super::PENDING)
            .map_err(io_error("inspect", &self.root))?
            || self
                .marker(super::CONFIRMED)
                .map_err(io_error("inspect", &self.root))?
        {
            return Err(UpdateError::Response(
                "an update transaction already exists",
            ));
        }

        let manifest_bytes = read_bounded(&self.root.join(MANIFEST), MANIFEST_LIMIT)?;
        let signature = read_bounded(&self.root.join(SIGNATURE), SIGNATURE_BYTES)?;
        UnparsedPublicKey::new(&ED25519, publisher_key)
            .verify(&manifest_bytes, &signature)
            .map_err(|_| {
                UpdateError::SignatureInvalid("untrusted Windows release manifest".into())
            })?;
        let manifest: ReleaseManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|_| UpdateError::Response("invalid Windows release manifest"))?;
        let expected_archive = UpdatePlatform::WindowsX64.archive_name(expected_tag);
        if Version::parse(expected_tag).is_none()
            || manifest.schema != 1
            || manifest.product != "hull"
            || manifest.platform != "windows-x64"
            || manifest.version != expected_tag
            || manifest.archive != expected_archive
        {
            return Err(UpdateError::Response(
                "Windows release manifest does not match the requested update",
            ));
        }

        let archive_path = self.root.join(expected_archive);
        let archive = verified_archive(&archive_path, &manifest)?;
        let temporary = tempfile::Builder::new()
            .prefix("update-extract-")
            .tempdir_in(&self.root)
            .map_err(io_error("create staging directory in", &self.root))?;
        extract_archive(archive, temporary.path())?;
        let temporary_name = temporary
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(UpdateError::Response("invalid staging directory name"))?;
        self.rename(temporary_name, STAGED)
            .map_err(io_error("publish staged release in", &self.root))
    }
}

fn open_input(path: &Path) -> Result<File, UpdateError> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(io_error("open update input", path))?;
    let metadata = file
        .metadata()
        .map_err(io_error("inspect update input", path))?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(UpdateError::Response("update input must be a regular file"));
    }
    Ok(file)
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, UpdateError> {
    let mut bytes = Vec::new();
    open_input(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error("read update input", path))?;
    if bytes.len() > limit {
        return Err(UpdateError::TooLarge {
            limit: limit as u64,
        });
    }
    Ok(bytes)
}

fn verified_archive(path: &Path, manifest: &ReleaseManifest) -> Result<File, UpdateError> {
    if manifest.archive_bytes > ARCHIVE_BYTE_LIMIT {
        return Err(UpdateError::TooLarge {
            limit: ARCHIVE_BYTE_LIMIT,
        });
    }
    let mut file = open_input(path)?;
    if file
        .metadata()
        .map_err(io_error("inspect archive", path))?
        .len()
        != manifest.archive_bytes
    {
        return Err(UpdateError::ChecksumMismatch);
    }
    let expected = ContentHash::new(manifest.sha256.as_str())
        .map_err(|_| UpdateError::Response("invalid Windows archive SHA-256"))?;
    let mut hash = Sha256::new();
    let mut input = (&mut file).take(manifest.archive_bytes + 1);
    let mut buffer = vec![0; 64 * 1024];
    let mut count = 0;
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(io_error("hash archive", path))?;
        if read == 0 {
            break;
        }
        count += read as u64;
        hash.update(&buffer[..read]);
    }
    if count != manifest.archive_bytes
        || ContentHash::from_sha256_digest(hash.finalize().into()) != expected
    {
        return Err(UpdateError::ChecksumMismatch);
    }
    // Keep the same handle open through extraction so the verified input cannot be replaced.
    file.rewind().map_err(io_error("rewind archive", path))?;
    Ok(file)
}

fn extract_archive(archive: File, destination: &Path) -> Result<(), UpdateError> {
    let invalid = |_| UpdateError::Response("invalid Windows ZIP archive");
    let mut archive = zip::ZipArchive::new(archive).map_err(invalid)?;
    if archive.len() != FILES.len() {
        return Err(UpdateError::Response("unexpected Windows ZIP file list"));
    }
    archive.validate_header_consistency().map_err(invalid)?;

    let mut seen = HashSet::new();
    let mut remaining = ARCHIVE_BYTE_LIMIT;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(invalid)?;
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| UpdateError::Response("invalid Windows ZIP file name"))?;
        if !entry.is_file()
            || entry.is_symlink()
            || !FILES.contains(&name)
            || !seen.insert(name.to_owned())
        {
            return Err(UpdateError::Response("unexpected Windows ZIP entry"));
        }
        let length = entry.size();
        remaining = remaining.checked_sub(length).ok_or(UpdateError::TooLarge {
            limit: ARCHIVE_BYTE_LIMIT,
        })?;
        let path = destination.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error("create update folder", parent))?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io_error("create staged file", &path))?;
        let copied = io::copy(&mut entry.by_ref().take(length + 1), &mut file)
            .map_err(io_error("extract staged file", &path))?;
        if copied != length {
            return Err(UpdateError::Response(
                "Windows ZIP entry size does not match",
            ));
        }
        file.sync_all()
            .map_err(io_error("flush staged file", &path))?;
    }
    Ok(())
}
