use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunId, SeatId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::{PortableDefinitionEntity, PortableSourceReference, Store, StoreError, project_paths};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectFileWriteError {
    InvalidPath,
    Conflict,
    Io,
}

/// Replaces or removes one project file after checking its observed content hash.
pub(crate) fn atomic_replace_project_file<R: Read>(
    root: &Path,
    path: &ProjectRelativePath,
    expected_hash: Option<&ContentHash>,
    after: Option<R>,
) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let root = project_paths::canonical_project_root(root)
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let target = project_paths::checked_target_path(&root, path, after.is_some())
        .map_err(|_| ProjectFileWriteError::InvalidPath)?;
    let current_hash = hash_project_file(&target)?;
    if current_hash.as_ref() != expected_hash {
        return Err(ProjectFileWriteError::Conflict);
    }

    let Some(mut after) = after else {
        if current_hash.is_none() {
            return Ok(None);
        }
        fs::remove_file(&target).map_err(|_| ProjectFileWriteError::Io)?;
        return Ok(None);
    };
    let parent = target.parent().ok_or(ProjectFileWriteError::InvalidPath)?;
    let permissions = fs::metadata(&target)
        .ok()
        .map(|metadata| metadata.permissions());
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o666));
    let mut temporary = builder
        .tempfile_in(parent)
        .map_err(|_| ProjectFileWriteError::Io)?;
    io::copy(&mut after, &mut temporary).map_err(|_| ProjectFileWriteError::Io)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(temporary.path(), permissions)
            .map_err(|_| ProjectFileWriteError::Io)?;
    }
    let after_hash = hash_project_file(temporary.path())?.ok_or(ProjectFileWriteError::Io)?;
    temporary
        .persist(&target)
        .map_err(|_| ProjectFileWriteError::Io)?;
    Ok(Some(after_hash))
}

fn hash_project_file(path: &Path) -> Result<Option<ContentHash>, ProjectFileWriteError> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ProjectFileWriteError::Io),
    };
    if !file
        .metadata()
        .map_err(|_| ProjectFileWriteError::Io)?
        .is_file()
    {
        return Err(ProjectFileWriteError::InvalidPath);
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| ProjectFileWriteError::Io)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        hex.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
        hex.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
    }
    Ok(Some(
        ContentHash::new(hex).map_err(|_| ProjectFileWriteError::Io)?,
    ))
}

/// Input for the lead seat's fixed-path portable instruction update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaceLeadSeatInstruction {
    pub project_root: PathBuf,
    pub project: ProjectId,
    pub run: RunId,
    pub expected_source: PortableSourceReference,
    pub before_bytes: Vec<u8>,
    pub bytes: Vec<u8>,
    pub owner: SeatId,
}

impl Store {
    /// Compares the portable source before installation, atomically replaces its file, then
    /// commits the new source hash. A Store failure after replacement triggers a hash-checked
    /// compensation because the filesystem and SQLite cannot commit as one transaction.
    pub fn replace_lead_seat_instruction(
        &self,
        input: ReplaceLeadSeatInstruction,
    ) -> Result<ContentHash, StoreError> {
        let PortableDefinitionEntity::Seat(seat) = input.expected_source.entity else {
            return Err(StoreError::InvalidProjectDefinition);
        };
        let source = input.expected_source.source;
        if ContentHash::sha256(&input.before_bytes) != source.content_hash {
            return Err(StoreError::SourceRevisionChanged);
        }
        if seat != input.owner {
            return Err(StoreError::WrongOwner);
        }
        let root = project_paths::canonical_project_root(&input.project_root)?;

        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.owner)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            transaction.commit()?;
            Ok(())
        })?;

        let after_hash = atomic_replace_project_file(
            &root,
            &source.path,
            Some(&source.content_hash),
            Some(std::io::Cursor::new(input.bytes.as_slice())),
        )
        .map_err(|error| match error {
            ProjectFileWriteError::Conflict => StoreError::SourceRevisionChanged,
            ProjectFileWriteError::InvalidPath => StoreError::InvalidProjectFilePath,
            ProjectFileWriteError::Io => StoreError::Io(std::io::Error::other(
                "portable instruction atomic replacement failed",
            )),
        })?
        .ok_or(StoreError::SourceRevisionChanged)?;

        let metadata = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::validate_run_owner(&transaction, input.run, input.project, input.owner)?;
            validate_portable_source(
                &transaction,
                input.project,
                seat,
                &source.path,
                &source.content_hash,
            )?;
            let updated = transaction.execute(
                "UPDATE portable_definition_sources SET content_hash=?4
                  WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2
                    AND path=?3 AND content_hash=?5",
                params![
                    input.project.to_string(),
                    seat.to_string(),
                    source.path.as_str(),
                    after_hash.as_str(),
                    source.content_hash.as_str(),
                ],
            )?;
            if updated != 1 {
                return Err(StoreError::SourceRevisionChanged);
            }
            transaction.commit()?;
            Ok(())
        });

        if let Err(error) = metadata {
            let restored = atomic_replace_project_file(
                &root,
                &source.path,
                Some(&after_hash),
                Some(std::io::Cursor::new(input.before_bytes.as_slice())),
            );
            if !matches!(restored, Ok(Some(ref hash)) if hash == &source.content_hash) {
                return Err(StoreError::Io(std::io::Error::other(
                    "portable instruction metadata failed and the file could not be safely restored",
                )));
            }
            return Err(error);
        }

        Ok(after_hash)
    }
}

fn validate_portable_source(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    path: &ProjectRelativePath,
    expected_hash: &ContentHash,
) -> Result<(), StoreError> {
    let current: Option<(String, String)> = transaction
        .query_row(
            "SELECT path,content_hash FROM portable_definition_sources
              WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((current_path, current_hash))
            if current_path == path.as_str() && current_hash == expected_hash.as_str() =>
        {
            Ok(())
        }
        _ => Err(StoreError::SourceRevisionChanged),
    }
}

#[cfg(test)]
mod tests;
