//! Stages an authenticated Windows release beside the current installation.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use hull_core::ContentHash;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

use super::{RETIRING, STAGED, Transaction};
use crate::update::{
    UpdateError, UpdatePlatform, WINDOWS_MANIFEST, WINDOWS_SIGNATURE, io_error,
    windows_archive::extract_archive,
    windows_manifest::{MANIFEST_LIMIT, ReleaseManifest, SIGNATURE_BYTES},
};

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
            || self
                .has_slot(RETIRING)
                .map_err(io_error("inspect", &self.root))?
        {
            return Err(UpdateError::Response(
                "an update transaction already exists",
            ));
        }

        let manifest_bytes = read_bounded(&self.root.join(WINDOWS_MANIFEST), MANIFEST_LIMIT)?;
        let signature = read_bounded(&self.root.join(WINDOWS_SIGNATURE), SIGNATURE_BYTES)?;
        let manifest =
            ReleaseManifest::verify(&manifest_bytes, &signature, publisher_key, expected_tag)?;
        let archive_path = self
            .root
            .join(UpdatePlatform::WindowsX64.archive_name(expected_tag));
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
    let mut file = open_input(path)?;
    if file
        .metadata()
        .map_err(io_error("inspect archive", path))?
        .len()
        != manifest.archive_bytes
    {
        return Err(UpdateError::ChecksumMismatch);
    }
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
        || ContentHash::from_sha256_digest(hash.finalize().into()) != manifest.sha256
    {
        return Err(UpdateError::ChecksumMismatch);
    }
    // Keep the same handle open through extraction so the verified input cannot be replaced.
    file.rewind().map_err(io_error("rewind archive", path))?;
    Ok(file)
}
