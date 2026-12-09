//! First-run installation into a private per-user Windows directory.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

use super::{UpdateError, io_error, windows_transaction::Transaction};
use crate::project_root::windows::open_project_path;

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

/// Copies the running extracted release into a private, stable per-user installation.
/// This only accepts a fresh installation. Updating an existing slot uses the update transaction.
pub fn install_managed_windows_layout() -> Result<PathBuf, UpdateError> {
    let executable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(io_error("locate running Hull", Path::new("hull-app.exe")))?;
    let source = executable
        .parent()
        .ok_or(UpdateError::Response("running Hull has no release folder"))?;
    if executable != source.join("hull-app.exe") {
        return Err(UpdateError::Response(
            "start installation from an extracted Hull release",
        ));
    }
    let _source_pins =
        open_project_path(source).map_err(io_error("pin extracted release", source))?;
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(UpdateError::Response(
            "Windows local application data is unavailable",
        ))?;
    let root = local.join("Hull Desktop");
    if root.starts_with(source) || source.starts_with(&root) {
        return Err(UpdateError::Response(
            "the extracted release overlaps the managed installation",
        ));
    }
    let private = hull_store::prepare_data_root(&root)
        .map_err(io_error("prepare private installation", &root))?;
    private
        .verify_private()
        .map_err(io_error("verify private installation", &root))?;
    let transaction =
        Transaction::open(&root).map_err(io_error("lock private installation", &root))?;
    transaction
        .bootstrap_from_layout(source)
        .map_err(io_error("install Hull into", &root))?;
    Ok(root.join("installed/hull-app.exe"))
}

/// Copies the fixed release layout and authenticates the executable checksums.
pub(super) fn copy_verified_layout(source: &Path, destination: &Path) -> io::Result<()> {
    for name in FILES {
        let source_file = source.join(name);
        let target = destination.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_regular_file(&source_file, &target)?;
    }
    let checksums = fs::read_to_string(destination.join("SHA256SUMS.txt"))?;
    for name in EXECUTABLES {
        let expected = super::checksum_for(&checksums, name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "release executable has no checksum",
            )
        })?;
        let actual = hash_file(&destination.join(name))?;
        if actual != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "release executable does not match its checksum",
            ));
        }
    }
    Ok(())
}

fn copy_regular_file(source: &Path, target: &Path) -> io::Result<()> {
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)?;
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid release input",
        ));
    }
    let mut output = File::create_new(target)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
    }
    output.sync_all()
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hull_core::ContentHash::from_sha256_digest(digest.finalize().into()).to_string())
}
