use super::merkle::{
    HashBytes, chunk_count, commitment_root, decode_hash, encode_hash, leaf_hash, node_hash,
    validate_commitment_shape,
};
use crate::RuntimeError;
use hull_core::{ArtifactIntegrityCommitment, ArtifactRef, ProjectRelativePath, RunId};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub(super) const INDEX_MAGIC: [u8; 8] = *b"HULLIDX1";
pub(super) const INDEX_HEADER_BYTES: usize = 101;

#[derive(Clone, Copy)]
pub(super) struct IndexHeader {
    pub(super) version: u8,
    pub(super) chunk_size_bytes: u32,
    pub(super) total_bytes: u64,
    pub(super) content_hash: HashBytes,
    pub(super) chunk_count: u64,
    pub(super) padded_leaves: u64,
    pub(super) tree_root: HashBytes,
}

pub(super) fn read_verified_page(
    root: &Path,
    artifact: &ArtifactRef,
    byte_offset: u64,
) -> Result<Vec<u8>, RuntimeError> {
    let commitment = artifact
        .integrity_commitment
        .as_ref()
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    validate_commitment_shape(commitment, commitment.total_bytes)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let chunk_size = u64::from(commitment.chunk_size_bytes);
    if (commitment.total_bytes > 0 && byte_offset >= commitment.total_bytes)
        || (commitment.total_bytes > 0 && !byte_offset.is_multiple_of(chunk_size))
        || (commitment.total_bytes == 0 && byte_offset != 0)
    {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    let chunk_index = byte_offset / chunk_size;
    let page = read_page_bytes(
        root,
        artifact,
        byte_offset,
        commitment.total_bytes,
        chunk_size,
    )?;
    verify_page_proof(root, artifact, commitment, chunk_index, &page)?;
    Ok(page)
}

fn read_page_bytes(
    root: &Path,
    artifact: &ArtifactRef,
    byte_offset: u64,
    total_bytes: u64,
    chunk_size: u64,
) -> Result<Vec<u8>, RuntimeError> {
    let expected_length = total_bytes.saturating_sub(byte_offset).min(chunk_size);
    let page_length =
        usize::try_from(expected_length).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let mut artifact_file = crate::workflows::open_artifact_file(root, artifact)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    if artifact_file
        .metadata()
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?
        .len()
        != total_bytes
    {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    artifact_file
        .seek(SeekFrom::Start(byte_offset))
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let mut page = vec![0_u8; page_length];
    artifact_file
        .read_exact(&mut page)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    Ok(page)
}

fn verify_page_proof(
    root: &Path,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    chunk_index: u64,
    page: &[u8],
) -> Result<(), RuntimeError> {
    let mut index_file = open_index_file(root, commitment)?;
    let header = read_index_header(&mut index_file)?;
    let index_length = index_file
        .metadata()
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?
        .len();
    validate_index_header(&header, artifact, commitment, index_length)?;
    if chunk_index >= header.chunk_count {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    let mut current =
        leaf_hash(chunk_index, page).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let mut node_index = header
        .padded_leaves
        .checked_add(chunk_index)
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let max_node_index = header
        .padded_leaves
        .checked_mul(2)
        .and_then(|count| count.checked_sub(1))
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    while node_index > 1 {
        let sibling = read_index_node(&mut index_file, node_index ^ 1, max_node_index)?;
        current = if node_index & 1 == 0 {
            node_hash(&current, &sibling)
        } else {
            node_hash(&sibling, &current)
        };
        node_index /= 2;
    }
    verify_page_root(&current, &header, artifact, commitment)
}

fn verify_page_root(
    tree_root: &HashBytes,
    header: &IndexHeader,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
) -> Result<(), RuntimeError> {
    let content_hash_bytes =
        decode_hash(&artifact.content_hash).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let actual_root = commitment_root(
        commitment.version,
        commitment.chunk_size_bytes,
        commitment.total_bytes,
        &content_hash_bytes,
        tree_root,
    )
    .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    if tree_root != &header.tree_root
        || encode_hash(actual_root).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?
            != commitment.merkle_root
    {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    Ok(())
}

fn validate_index_header(
    header: &IndexHeader,
    artifact: &ArtifactRef,
    commitment: &ArtifactIntegrityCommitment,
    index_length: u64,
) -> Result<(), RuntimeError> {
    let content_hash =
        decode_hash(&artifact.content_hash).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let expected_count = chunk_count(commitment.total_bytes, commitment.chunk_size_bytes)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let expected_padded = expected_count
        .checked_next_power_of_two()
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let expected_nodes = expected_padded
        .checked_mul(2)
        .and_then(|count| count.checked_sub(1))
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let expected_length = expected_nodes
        .checked_mul(32)
        .and_then(|length| length.checked_add(INDEX_HEADER_BYTES as u64))
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    if header.version != commitment.version
        || header.chunk_size_bytes != commitment.chunk_size_bytes
        || header.total_bytes != commitment.total_bytes
        || header.content_hash != content_hash
        || header.chunk_count != expected_count
        || header.padded_leaves != expected_padded
        || index_length != expected_length
    {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    Ok(())
}

fn open_index_file(
    root: &Path,
    commitment: &ArtifactIntegrityCommitment,
) -> Result<File, RuntimeError> {
    let path =
        index_relative_path(commitment).map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    crate::workflows::open_artifact_path(root, &path)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)
}

fn read_index_header(file: &mut File) -> Result<IndexHeader, RuntimeError> {
    let mut bytes = [0_u8; INDEX_HEADER_BYTES];
    file.read_exact(&mut bytes)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let mut offset = 0_usize;
    let magic = take_array::<8>(&bytes, &mut offset)?;
    if magic != INDEX_MAGIC {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    let version = take_array::<1>(&bytes, &mut offset)?
        .first()
        .copied()
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let chunk_size_bytes = u32::from_be_bytes(take_array::<4>(&bytes, &mut offset)?);
    let total_bytes = u64::from_be_bytes(take_array::<8>(&bytes, &mut offset)?);
    let content_hash = take_array::<32>(&bytes, &mut offset)?;
    let chunk_count = u64::from_be_bytes(take_array::<8>(&bytes, &mut offset)?);
    let padded_leaves = u64::from_be_bytes(take_array::<8>(&bytes, &mut offset)?);
    let tree_root = take_array::<32>(&bytes, &mut offset)?;
    if offset != INDEX_HEADER_BYTES {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    Ok(IndexHeader {
        version,
        chunk_size_bytes,
        total_bytes,
        content_hash,
        chunk_count,
        padded_leaves,
        tree_root,
    })
}

fn take_array<const N: usize>(bytes: &[u8], offset: &mut usize) -> Result<[u8; N], RuntimeError> {
    let end = offset
        .checked_add(N)
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let slice = bytes
        .get(*offset..end)
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    let result = slice
        .try_into()
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    *offset = end;
    Ok(result)
}

fn read_index_node(
    file: &mut File,
    node_index: u64,
    max_node_index: u64,
) -> Result<HashBytes, RuntimeError> {
    if node_index == 0 || node_index > max_node_index {
        return Err(RuntimeError::WorkEvidenceArtifactRead);
    }
    let position = node_index
        .checked_sub(1)
        .and_then(|index| index.checked_mul(32))
        .and_then(|offset| offset.checked_add(INDEX_HEADER_BYTES as u64))
        .ok_or(RuntimeError::WorkEvidenceArtifactRead)?;
    file.seek(SeekFrom::Start(position))
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    let mut bytes = [0_u8; 32];
    file.read_exact(&mut bytes)
        .map_err(|_| RuntimeError::WorkEvidenceArtifactRead)?;
    Ok(bytes)
}

pub(super) fn write_immutable_index(
    root: &Path,
    commitment: &ArtifactIntegrityCommitment,
    bytes: &[u8],
) -> Result<(), RuntimeError> {
    let relative = index_relative_path(commitment)?;
    let final_path = root.join(relative.as_str());
    let parent = final_path.parent().ok_or(RuntimeError::ArtifactWrite)?;
    fs::create_dir_all(parent).map_err(|_| RuntimeError::ArtifactWrite)?;
    let parent_metadata = fs::symlink_metadata(parent).map_err(|_| RuntimeError::ArtifactWrite)?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err(RuntimeError::ArtifactWrite);
    }
    if path_exists(&final_path)? {
        return validate_existing_index(&final_path, bytes);
    }
    let temporary = parent.join(format!(".{}.{}.tmp", commitment.merkle_root, RunId::new()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.write_all(bytes)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.sync_all().map_err(|_| RuntimeError::ArtifactWrite)?;
        drop(file);
        match fs::hard_link(&temporary, &final_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                validate_existing_index(&final_path, bytes)?;
            }
            Err(_) => return Err(RuntimeError::ArtifactWrite),
        }
        fs::remove_file(&temporary).map_err(|_| RuntimeError::ArtifactWrite)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| RuntimeError::ArtifactWrite)
    })();
    if result.is_err()
        && let Err(error) = fs::remove_file(&temporary)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(kind = ?error.kind(), "could not remove temporary work evidence index");
    }
    result
}

fn validate_existing_index(path: &Path, expected: &[u8]) -> Result<(), RuntimeError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| RuntimeError::ArtifactWrite)?;
    if metadata.file_type().is_symlink()
        || !metadata.file_type().is_file()
        || metadata.len()
            != u64::try_from(expected.len()).map_err(|_| RuntimeError::ArtifactWrite)?
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let mut existing = File::open(path).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut offset = 0_usize;
    let mut buffer = [0_u8; 8192];
    while offset < expected.len() {
        let end = offset
            .checked_add(buffer.len())
            .ok_or(RuntimeError::ArtifactWrite)?
            .min(expected.len());
        let length = end.checked_sub(offset).ok_or(RuntimeError::ArtifactWrite)?;
        let expected_chunk = expected
            .get(offset..end)
            .ok_or(RuntimeError::ArtifactWrite)?;
        let buffer_slice = buffer
            .get_mut(..length)
            .ok_or(RuntimeError::ArtifactWrite)?;
        existing
            .read_exact(buffer_slice)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        if buffer.get(..length) != Some(expected_chunk) {
            return Err(RuntimeError::ArtifactWrite);
        }
        offset = end;
    }
    Ok(())
}

fn path_exists(path: &Path) -> Result<bool, RuntimeError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(RuntimeError::ArtifactWrite),
    }
}

fn index_relative_path(
    commitment: &ArtifactIntegrityCommitment,
) -> Result<ProjectRelativePath, RuntimeError> {
    ProjectRelativePath::new(format!(
        ".hull-artifact-integrity/{}.mtree",
        commitment.merkle_root
    ))
    .map_err(|_| RuntimeError::ArtifactWrite)
}
