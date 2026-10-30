//! Descriptor-relative private reads, with an optional allocation bound for recovery requests.

use super::{
    c_name, checkpoint_components, checkpoint_read_cause, inode, is_definitively_unsafe,
    is_not_found, open_artifact_root, open_directory_chain, open_private_file, private_identity,
};
use crate::RuntimeError;
use crate::transcript_artifacts::{CheckpointArtifactReadError, artifact_write_cause};
use std::{fs::File, io::Read, path::Path};

pub(super) fn read_beneath_classified(
    artifact_root: &Path,
    relative_path: &hull_core::ProjectRelativePath,
    max_bytes: Option<u64>,
) -> Result<Option<Vec<u8>>, CheckpointArtifactReadError> {
    let (directory_names, file_name) =
        checkpoint_components(relative_path).map_err(|_| CheckpointArtifactReadError::Unsafe)?;
    let (canonical_root, root) = open_artifact_root(artifact_root).map_err(unavailable)?;
    let directory = match open_directory_chain(
        root.try_clone()
            .map_err(|error| unavailable(artifact_write_cause(error)))?,
        &directory_names,
        false,
    ) {
        Ok(directory) => directory,
        Err(error) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(classify(error)),
    };
    let file_name = c_name(&file_name).map_err(|_| CheckpointArtifactReadError::Unsafe)?;
    let mut file = match open_private_file(&directory, &file_name) {
        Ok(file) => file,
        Err(error) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(classify(error)),
    };
    let identity = private_identity(&root, &directory, &file).map_err(unavailable)?;
    let bytes = read_bytes(&mut file, max_bytes)?;
    let (current_root_path, current_root) =
        open_artifact_root(artifact_root).map_err(unavailable)?;
    if current_root_path != canonical_root
        || inode(
            &current_root
                .metadata()
                .map_err(|error| unavailable(artifact_write_cause(error)))?,
        ) != (identity.root_device, identity.root_inode)
    {
        return Err(CheckpointArtifactReadError::Unavailable(
            RuntimeError::ContextCheckpointUnavailable,
        ));
    }
    let current_directory =
        open_directory_chain(current_root, &directory_names, false).map_err(classify)?;
    if inode(
        &current_directory.metadata().map_err(|error| {
            CheckpointArtifactReadError::Unavailable(artifact_write_cause(error))
        })?,
    ) != (identity.parent_device, identity.parent_inode)
    {
        return Err(CheckpointArtifactReadError::Unsafe);
    }
    let mut current_file = open_private_file(&current_directory, &file_name).map_err(classify)?;
    if inode(
        &current_file.metadata().map_err(|error| {
            CheckpointArtifactReadError::Unavailable(artifact_write_cause(error))
        })?,
    ) != (identity.file_device, identity.file_inode)
    {
        return Err(CheckpointArtifactReadError::Unsafe);
    }
    if read_bytes(&mut current_file, max_bytes)? != bytes {
        return Err(CheckpointArtifactReadError::Unsafe);
    }
    Ok(Some(bytes))
}

fn read_bytes(
    file: &mut File,
    max_bytes: Option<u64>,
) -> Result<Vec<u8>, CheckpointArtifactReadError> {
    let mut bytes = Vec::new();
    if let Some(limit) = max_bytes {
        let read_limit = limit
            .checked_add(1)
            .ok_or(CheckpointArtifactReadError::Unsafe)?;
        file.take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(|error| unavailable(artifact_write_cause(error)))?;
        if u64::try_from(bytes.len()).map_or(true, |length| length > limit) {
            return Err(CheckpointArtifactReadError::Unsafe);
        }
    } else {
        file.read_to_end(&mut bytes)
            .map_err(|error| unavailable(artifact_write_cause(error)))?;
    }
    Ok(bytes)
}

fn unavailable(error: RuntimeError) -> CheckpointArtifactReadError {
    CheckpointArtifactReadError::Unavailable(checkpoint_read_cause(error))
}

fn classify(error: RuntimeError) -> CheckpointArtifactReadError {
    if is_definitively_unsafe(&error) {
        CheckpointArtifactReadError::Unsafe
    } else {
        unavailable(error)
    }
}

#[cfg(test)]
mod tests {
    use crate::transcript_artifacts::{
        CheckpointArtifactReadError, read_bounded_private_artifact_beneath,
        write_private_artifact_beneath,
    };
    use hull_core::ProjectRelativePath;

    #[test]
    fn private_request_read_accepts_exact_bound_and_rejects_extra_byte() {
        let root = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("requests/one.json").unwrap();
        write_private_artifact_beneath(root.path(), &path, b"12345").unwrap();
        assert!(matches!(
            read_bounded_private_artifact_beneath(root.path(), &path, 5),
            Ok(Some(bytes)) if bytes == b"12345"
        ));
        assert!(matches!(
            read_bounded_private_artifact_beneath(root.path(), &path, 4),
            Err(CheckpointArtifactReadError::Unsafe)
        ));
    }

    #[test]
    fn private_request_read_rejects_symlink_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("requests/one.json").unwrap();
        write_private_artifact_beneath(root.path(), &path, b"request").unwrap();
        let outside = root.path().join("outside");
        std::fs::write(&outside, b"request").unwrap();
        let target = root.path().join("requests/one.json");
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(outside, target).unwrap();
        assert!(matches!(
            read_bounded_private_artifact_beneath(root.path(), &path, 32),
            Err(CheckpointArtifactReadError::Unsafe)
        ));
    }
}
