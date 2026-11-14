use std::{
    ffi::OsString,
    fs,
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use hull_core::{ContentHash, ProjectRelativePath};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::StoreError;

use super::MAX_BEFORE_IMAGE_BYTES_PER_SEAT;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationEntryIdentity {
    pub parent_device: u64,
    pub parent_inode: u64,
    pub leaf_name_hex: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMutationTarget {
    pub absolute_path: PathBuf,
    pub display_path: String,
    pub identity: ProjectMutationEntryIdentity,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredMutationTarget {
    absolute_path_hex: String,
    display_path: String,
    parent_device: u64,
    parent_inode: u64,
    leaf_name_hex: String,
}

pub(super) struct DecodedMutationTarget {
    pub(super) path: String,
    pub(super) absolute_path: PathBuf,
    pub(super) identity: Option<ProjectMutationEntryIdentity>,
    pub(super) recorded_relative_path: Option<ProjectRelativePath>,
}

pub(super) fn encode_mutation_target(target: &ProjectMutationTarget) -> Result<String, StoreError> {
    if !target.absolute_path.is_absolute() || target.display_path.is_empty() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    let leaf = target
        .absolute_path
        .file_name()
        .ok_or(StoreError::InvalidProjectFilePath)?;
    if hex(leaf.as_bytes()) != target.identity.leaf_name_hex
        || identity_for_path(&target.absolute_path)? != target.identity
    {
        return Err(StoreError::InvalidProjectFilePath);
    }
    let stored = StoredMutationTarget {
        absolute_path_hex: hex(target.absolute_path.as_os_str().as_bytes()),
        display_path: target.display_path.clone(),
        parent_device: target.identity.parent_device,
        parent_inode: target.identity.parent_inode,
        leaf_name_hex: target.identity.leaf_name_hex.clone(),
    };
    serde_json::to_string(&stored)
        .map(|record| format!("v1:{record}"))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn decode_mutation_target(
    stored_path: &str,
    root_identity: &str,
) -> Result<DecodedMutationTarget, StoreError> {
    if let Some((version, payload)) = stored_path.split_once(':')
        && let Some(number) = version
            .strip_prefix('v')
            .and_then(|value| value.parse::<u32>().ok())
    {
        if number != 1 {
            return Err(StoreError::MalformedRecord);
        }
        let stored: StoredMutationTarget = serde_json::from_str(payload)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let absolute_path =
            PathBuf::from(OsString::from_vec(decode_hex(&stored.absolute_path_hex)?));
        let leaf = absolute_path
            .file_name()
            .ok_or(StoreError::MalformedRecord)?;
        let identity = ProjectMutationEntryIdentity {
            parent_device: stored.parent_device,
            parent_inode: stored.parent_inode,
            leaf_name_hex: stored.leaf_name_hex,
        };
        if !absolute_path.is_absolute()
            || stored.display_path.is_empty()
            || hex(leaf.as_bytes()) != identity.leaf_name_hex
        {
            return Err(StoreError::MalformedRecord);
        }
        return Ok(DecodedMutationTarget {
            path: stored.display_path,
            absolute_path,
            identity: Some(identity),
            recorded_relative_path: None,
        });
    }
    let relative = ProjectRelativePath::new(stored_path.to_owned())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(DecodedMutationTarget {
        path: relative.as_str().to_owned(),
        absolute_path: PathBuf::from(root_identity).join(relative.as_str()),
        identity: None,
        recorded_relative_path: Some(relative),
    })
}

pub(super) fn identity_for_path(path: &Path) -> Result<ProjectMutationEntryIdentity, StoreError> {
    let parent = path.parent().ok_or(StoreError::InvalidProjectFilePath)?;
    let leaf = path.file_name().ok_or(StoreError::InvalidProjectFilePath)?;
    let metadata = fs::metadata(parent)?;
    if !metadata.is_dir() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    Ok(ProjectMutationEntryIdentity {
        parent_device: metadata.dev(),
        parent_inode: metadata.ino(),
        leaf_name_hex: hex(leaf.as_bytes()),
    })
}

pub(super) fn hash_file(path: &Path) -> Result<ContentHash, StoreError> {
    const HEX: &[u8] = b"0123456789abcdef";

    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    ContentHash::new(hex).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

pub(super) fn read_before_image(path: &Path) -> Result<Vec<u8>, StoreError> {
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(StoreError::InvalidProjectFilePath);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BEFORE_IMAGE_BYTES_PER_SEAT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BEFORE_IMAGE_BYTES_PER_SEAT as u64 {
        return Err(StoreError::ProjectMutationFileTooLarge);
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(value: &str) -> Result<Vec<u8>, StoreError> {
    let mut bytes = Vec::with_capacity(value.len() / 2);
    let (pairs, remainder) = value.as_bytes().as_chunks::<2>();
    for &[high, low] in pairs {
        let high = hex_digit(high).ok_or(StoreError::MalformedRecord)?;
        let low = hex_digit(low).ok_or(StoreError::MalformedRecord)?;
        bytes.push((high << 4) | low);
    }
    if !remainder.is_empty() {
        return Err(StoreError::MalformedRecord);
    }
    Ok(bytes)
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}
