use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::Path,
};

use hull_core::ContentHash;
use sha2::{Digest, Sha256};

use super::{ARCHIVE_BYTE_LIMIT, UpdateError, io_error};

const FILES: &[&str] = &[
    "hull-app.exe",
    "hull.exe",
    "hull-updater.exe",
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

const EXECUTABLES: &[&str] = &[
    "hull-app.exe",
    "hull.exe",
    "hull-updater.exe",
    "cua-driver/cua-driver.exe",
    "cua-driver/cua-driver-uia.exe",
    "cua-driver/cua-cursor-theme.exe",
];

/// Checks the extracted executables against the checksum file inside the signed ZIP.
pub(super) fn verify_executable_checksums(folder: &Path) -> Result<ContentHash, UpdateError> {
    let path = folder.join("SHA256SUMS.txt");
    let checksums = fs::read(&path).map_err(io_error("read executable checksums", &path))?;
    if checksums.len() > 1024 {
        return Err(UpdateError::Response(
            "invalid Windows executable checksums",
        ));
    }
    let checksums = std::str::from_utf8(&checksums)
        .map_err(|_| UpdateError::Response("invalid Windows executable checksums"))?;
    let mut desktop = None;
    for name in EXECUTABLES {
        let expected = super::checksum_for(checksums, name)
            .ok_or(UpdateError::Response("missing Windows executable checksum"))?;
        let file = folder.join(name);
        let mut input = File::open(&file).map_err(io_error("open staged executable", &file))?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = input
                .read(&mut buffer)
                .map_err(io_error("hash staged executable", &file))?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        let actual = ContentHash::from_sha256_digest(digest.finalize().into());
        if actual.as_str() != expected {
            return Err(UpdateError::ChecksumMismatch);
        }
        if *name == "hull-app.exe" {
            desktop = Some(actual);
        }
    }
    desktop.ok_or(UpdateError::Response("missing Windows desktop executable"))
}

pub(super) fn extract_archive(archive: File, destination: &Path) -> Result<(), UpdateError> {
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
