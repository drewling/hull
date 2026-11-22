use super::index::{INDEX_HEADER_BYTES, INDEX_MAGIC, IndexHeader, write_immutable_index};
use crate::RuntimeError;
use hull_core::{
    ArtifactIntegrityCommitment, ContentHash, WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES,
};
use sha2::{Digest, Sha256};

pub(super) const COMMITMENT_VERSION: u8 = 1;
pub(super) const CHUNK_SIZE_BYTES: usize = WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES as usize;
pub(super) const CHUNK_SIZE_BYTES_U32: u32 = WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES;
pub(super) type HashBytes = [u8; 32];

/// Incrementally recomputes the version-1 commitment while the raw artifact hash is verified.
pub(crate) struct MerkleAccumulator {
    partial_chunk: Vec<u8>,
    levels: Vec<Option<HashBytes>>,
    leaf_count: u64,
}

impl MerkleAccumulator {
    pub(crate) fn new() -> Self {
        Self {
            partial_chunk: Vec::with_capacity(CHUNK_SIZE_BYTES),
            levels: Vec::new(),
            leaf_count: 0,
        }
    }

    pub(crate) fn update(&mut self, mut bytes: &[u8]) -> Result<(), RuntimeError> {
        while !bytes.is_empty() {
            let available = CHUNK_SIZE_BYTES
                .checked_sub(self.partial_chunk.len())
                .ok_or(RuntimeError::ArtifactWrite)?;
            let take = available.min(bytes.len());
            self.partial_chunk
                .extend_from_slice(bytes.get(..take).ok_or(RuntimeError::ArtifactWrite)?);
            bytes = bytes.get(take..).ok_or(RuntimeError::ArtifactWrite)?;
            if self.partial_chunk.len() == CHUNK_SIZE_BYTES {
                let leaf = leaf_hash(self.leaf_count, &self.partial_chunk)?;
                self.push_leaf(leaf)?;
                self.partial_chunk.clear();
            }
        }
        Ok(())
    }

    pub(crate) fn verify(
        mut self,
        commitment: &ArtifactIntegrityCommitment,
        content_hash: &ContentHash,
        total_bytes: u64,
    ) -> Result<(), RuntimeError> {
        validate_commitment_shape(commitment, total_bytes)?;
        if self.leaf_count == 0 || !self.partial_chunk.is_empty() {
            let leaf = leaf_hash(self.leaf_count, &self.partial_chunk)?;
            self.push_leaf(leaf)?;
            self.partial_chunk.clear();
        }
        let expected_count = chunk_count(total_bytes, commitment.chunk_size_bytes)?;
        if self.leaf_count != expected_count {
            return Err(RuntimeError::ArtifactWrite);
        }
        let padded = expected_count
            .checked_next_power_of_two()
            .ok_or(RuntimeError::ArtifactWrite)?;
        while self.leaf_count < padded {
            self.push_leaf(empty_leaf(self.leaf_count))?;
        }
        let level =
            usize::try_from(padded.trailing_zeros()).map_err(|_| RuntimeError::ArtifactWrite)?;
        let tree_root = self
            .levels
            .get(level)
            .and_then(Option::as_ref)
            .copied()
            .ok_or(RuntimeError::ArtifactWrite)?;
        let content_hash_bytes = decode_hash(content_hash)?;
        let actual_root = commitment_root(
            commitment.version,
            commitment.chunk_size_bytes,
            total_bytes,
            &content_hash_bytes,
            &tree_root,
        )?;
        if encode_hash(actual_root)? != commitment.merkle_root {
            return Err(RuntimeError::ArtifactWrite);
        }
        Ok(())
    }

    fn push_leaf(&mut self, leaf: HashBytes) -> Result<(), RuntimeError> {
        let mut current = leaf;
        let mut count = self.leaf_count;
        let mut level = 0_usize;
        while count & 1 == 1 {
            let left = self
                .levels
                .get_mut(level)
                .and_then(Option::take)
                .ok_or(RuntimeError::ArtifactWrite)?;
            current = node_hash(&left, &current);
            count >>= 1;
            level = level.checked_add(1).ok_or(RuntimeError::ArtifactWrite)?;
        }
        while self.levels.len() <= level {
            self.levels.push(None);
        }
        let slot = self
            .levels
            .get_mut(level)
            .ok_or(RuntimeError::ArtifactWrite)?;
        *slot = Some(current);
        self.leaf_count = self
            .leaf_count
            .checked_add(1)
            .ok_or(RuntimeError::ArtifactWrite)?;
        Ok(())
    }
}

/// Builds and durably publishes the proof index before returning its commitment.
pub(crate) fn create_integrity_index(
    root: &std::path::Path,
    content_hash: &ContentHash,
    bytes: &[u8],
) -> Result<ArtifactIntegrityCommitment, RuntimeError> {
    let total_bytes = u64::try_from(bytes.len()).map_err(|_| RuntimeError::ArtifactWrite)?;
    let (nodes, count, padded, tree_root) = build_tree(bytes)?;
    let content_hash_bytes = decode_hash(content_hash)?;
    let root_bytes = commitment_root(
        COMMITMENT_VERSION,
        CHUNK_SIZE_BYTES_U32,
        total_bytes,
        &content_hash_bytes,
        &tree_root,
    )?;
    let commitment = ArtifactIntegrityCommitment {
        version: COMMITMENT_VERSION,
        chunk_size_bytes: CHUNK_SIZE_BYTES_U32,
        total_bytes,
        merkle_root: encode_hash(root_bytes)?,
    };
    let index = encode_index(
        IndexHeader {
            version: COMMITMENT_VERSION,
            chunk_size_bytes: CHUNK_SIZE_BYTES_U32,
            total_bytes,
            content_hash: content_hash_bytes,
            chunk_count: count,
            padded_leaves: padded,
            tree_root,
        },
        &nodes,
    )?;
    write_immutable_index(root, &commitment, &index)?;
    Ok(commitment)
}

pub(super) fn validate_commitment_shape(
    commitment: &ArtifactIntegrityCommitment,
    total_bytes: u64,
) -> Result<(), RuntimeError> {
    if commitment.version != COMMITMENT_VERSION
        || commitment.chunk_size_bytes != CHUNK_SIZE_BYTES_U32
        || commitment.total_bytes != total_bytes
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(())
}

pub(super) fn chunk_count(total_bytes: u64, chunk_size_bytes: u32) -> Result<u64, RuntimeError> {
    if chunk_size_bytes == 0 {
        return Err(RuntimeError::ArtifactWrite);
    }
    let chunk_size = u64::from(chunk_size_bytes);
    let full = total_bytes / chunk_size;
    let remainder = if !total_bytes.is_multiple_of(chunk_size) {
        1
    } else {
        0
    };
    full.checked_add(remainder)
        .map(|count| count.max(1))
        .ok_or(RuntimeError::ArtifactWrite)
}

// Distinct first-byte tags separate leaves, internal nodes, padding leaves, and commitment roots.
pub(super) fn leaf_hash(index: u64, bytes: &[u8]) -> Result<HashBytes, RuntimeError> {
    let length = u32::try_from(bytes.len()).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut hasher = Sha256::new();
    hasher.update([0]);
    hasher.update(index.to_be_bytes());
    hasher.update(length.to_be_bytes());
    hasher.update(bytes);
    Ok(hasher.finalize().into())
}

pub(super) fn empty_leaf(index: u64) -> HashBytes {
    let mut hasher = Sha256::new();
    hasher.update([2]);
    hasher.update(index.to_be_bytes());
    hasher.finalize().into()
}

pub(super) fn node_hash(left: &HashBytes, right: &HashBytes) -> HashBytes {
    let mut hasher = Sha256::new();
    hasher.update([1]);
    hasher.update(left);
    hasher.update(right);
    hasher.finalize().into()
}

pub(super) fn commitment_root(
    version: u8,
    chunk_size_bytes: u32,
    total_bytes: u64,
    content_hash: &HashBytes,
    tree_root: &HashBytes,
) -> Result<HashBytes, RuntimeError> {
    let chunk_count = chunk_count(total_bytes, chunk_size_bytes)?;
    let mut hasher = Sha256::new();
    hasher.update([3]);
    hasher.update([version]);
    hasher.update(chunk_size_bytes.to_be_bytes());
    hasher.update(total_bytes.to_be_bytes());
    hasher.update(content_hash);
    hasher.update(chunk_count.to_be_bytes());
    hasher.update(tree_root);
    Ok(hasher.finalize().into())
}

pub(super) fn decode_hash(hash: &ContentHash) -> Result<HashBytes, RuntimeError> {
    let text = hash.as_str();
    let mut decoded = [0_u8; 32];
    for index in 0_usize..32 {
        let start = index.checked_mul(2).ok_or(RuntimeError::ArtifactWrite)?;
        let end = start.checked_add(2).ok_or(RuntimeError::ArtifactWrite)?;
        let pair = text.get(start..end).ok_or(RuntimeError::ArtifactWrite)?;
        let value = u8::from_str_radix(pair, 16).map_err(|_| RuntimeError::ArtifactWrite)?;
        let slot = decoded.get_mut(index).ok_or(RuntimeError::ArtifactWrite)?;
        *slot = value;
    }
    Ok(decoded)
}

pub(super) fn encode_hash(hash: HashBytes) -> Result<ContentHash, RuntimeError> {
    let mut text = String::with_capacity(64);
    for byte in hash {
        use std::fmt::Write as _;
        write!(&mut text, "{byte:02x}").map_err(|_| RuntimeError::ArtifactWrite)?;
    }
    ContentHash::new(text).map_err(|_| RuntimeError::ArtifactWrite)
}

fn build_tree(bytes: &[u8]) -> Result<(Vec<HashBytes>, u64, u64, HashBytes), RuntimeError> {
    let total_bytes = u64::try_from(bytes.len()).map_err(|_| RuntimeError::ArtifactWrite)?;
    let count = chunk_count(total_bytes, CHUNK_SIZE_BYTES_U32)?;
    let padded = count
        .checked_next_power_of_two()
        .ok_or(RuntimeError::ArtifactWrite)?;
    let padded_usize = usize::try_from(padded).map_err(|_| RuntimeError::ArtifactWrite)?;
    let node_length = padded_usize
        .checked_mul(2)
        .ok_or(RuntimeError::ArtifactWrite)?;
    let mut nodes = vec![[0_u8; 32]; node_length];
    if bytes.is_empty() {
        *nodes
            .get_mut(padded_usize)
            .ok_or(RuntimeError::ArtifactWrite)? = leaf_hash(0, &[])?;
    } else {
        for (index, chunk) in bytes.chunks(CHUNK_SIZE_BYTES).enumerate() {
            let leaf_index = padded_usize
                .checked_add(index)
                .ok_or(RuntimeError::ArtifactWrite)?;
            *nodes
                .get_mut(leaf_index)
                .ok_or(RuntimeError::ArtifactWrite)? = leaf_hash(
                u64::try_from(index).map_err(|_| RuntimeError::ArtifactWrite)?,
                chunk,
            )?;
        }
    }
    let actual_count = usize::try_from(count).map_err(|_| RuntimeError::ArtifactWrite)?;
    for index in actual_count..padded_usize {
        let node_index = padded_usize
            .checked_add(index)
            .ok_or(RuntimeError::ArtifactWrite)?;
        *nodes
            .get_mut(node_index)
            .ok_or(RuntimeError::ArtifactWrite)? =
            empty_leaf(u64::try_from(index).map_err(|_| RuntimeError::ArtifactWrite)?);
    }
    for index in (1..padded_usize).rev() {
        let left_index = index.checked_mul(2).ok_or(RuntimeError::ArtifactWrite)?;
        let right_index = left_index
            .checked_add(1)
            .ok_or(RuntimeError::ArtifactWrite)?;
        let left = nodes
            .get(left_index)
            .copied()
            .ok_or(RuntimeError::ArtifactWrite)?;
        let right = nodes
            .get(right_index)
            .copied()
            .ok_or(RuntimeError::ArtifactWrite)?;
        *nodes.get_mut(index).ok_or(RuntimeError::ArtifactWrite)? = node_hash(&left, &right);
    }
    let tree_root = nodes.get(1).copied().ok_or(RuntimeError::ArtifactWrite)?;
    Ok((nodes, count, padded, tree_root))
}

fn encode_index(header: IndexHeader, nodes: &[HashBytes]) -> Result<Vec<u8>, RuntimeError> {
    let capacity = nodes
        .len()
        .checked_sub(1)
        .and_then(|count| count.checked_mul(32))
        .and_then(|length| length.checked_add(INDEX_HEADER_BYTES))
        .ok_or(RuntimeError::ArtifactWrite)?;
    let mut output = Vec::with_capacity(capacity);
    output.extend_from_slice(&INDEX_MAGIC);
    output.push(header.version);
    output.extend_from_slice(&header.chunk_size_bytes.to_be_bytes());
    output.extend_from_slice(&header.total_bytes.to_be_bytes());
    output.extend_from_slice(&header.content_hash);
    output.extend_from_slice(&header.chunk_count.to_be_bytes());
    output.extend_from_slice(&header.padded_leaves.to_be_bytes());
    output.extend_from_slice(&header.tree_root);
    for node in nodes.iter().skip(1) {
        output.extend_from_slice(node);
    }
    if output.len() != capacity {
        return Err(RuntimeError::ArtifactWrite);
    }
    Ok(output)
}
