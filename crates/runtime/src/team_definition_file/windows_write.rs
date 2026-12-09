//! Guarded publication of the portable project team definition on Windows.

use super::*;
use std::io;

pub(super) fn write(
    bound: &BoundProjectRoot,
    definition: &ProjectTeamDefinition,
    expected_hash: Option<&ContentHash>,
) -> Result<ContentHash, ProjectTeamFileWriteError> {
    let file = TeamDefinitionFile::from_definition(definition);
    let text = toml::to_string_pretty(&file).map_err(|_| ProjectTeamFileWriteError::Serialize)?;
    if text.len() > MAX_TEAM_DEFINITION_BYTES {
        return Err(ProjectTeamFileWriteError::TooLarge);
    }
    let current = read_project_team_file(bound);
    match &current.status {
        ProjectTeamFileStatus::Invalid(_) => return Err(ProjectTeamFileWriteError::InvalidFile),
        ProjectTeamFileStatus::Unavailable(_) => return Err(ProjectTeamFileWriteError::Io),
        ProjectTeamFileStatus::Missing | ProjectTeamFileStatus::Found(_) => {}
    }
    if current.expected_hash.as_ref() != expected_hash {
        return Err(ProjectTeamFileWriteError::Conflict);
    }
    if matches!(current.status, ProjectTeamFileStatus::Found(found) if found == *definition) {
        return current
            .expected_hash
            .ok_or(ProjectTeamFileWriteError::Conflict);
    }
    bound
        .verify_current()
        .map_err(|_| ProjectTeamFileWriteError::Conflict)?;
    let relative = ProjectRelativePath::new(TEAM_DEFINITION_FILE_PATH)
        .map_err(|_| ProjectTeamFileWriteError::InvalidPath)?;
    match expected_hash {
        Some(expected) => {
            let identity = bound
                .existing_file_claim_identity(&relative)
                .map_err(map_io_error)?;
            if !bound
                .replace_file(&relative, &identity, expected, text.as_bytes())
                .map_err(map_io_error)?
            {
                return Err(ProjectTeamFileWriteError::Conflict);
            }
        }
        None => {
            if let Err(error) = bound.create_file(&relative, text.as_bytes())
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(map_io_error(error));
            }
        }
    }
    bound
        .verify_current()
        .map_err(|_| ProjectTeamFileWriteError::Conflict)?;
    let observed = read_project_team_file(bound);
    match observed.status {
        ProjectTeamFileStatus::Found(found) if found == *definition => {
            observed.expected_hash.ok_or(ProjectTeamFileWriteError::Io)
        }
        ProjectTeamFileStatus::Found(_) | ProjectTeamFileStatus::Missing => {
            Err(ProjectTeamFileWriteError::Conflict)
        }
        ProjectTeamFileStatus::Invalid(_) => Err(ProjectTeamFileWriteError::InvalidFile),
        ProjectTeamFileStatus::Unavailable(_) => Err(ProjectTeamFileWriteError::Io),
    }
}

fn map_io_error(error: io::Error) -> ProjectTeamFileWriteError {
    tracing::debug!(kind = ?error.kind(), os_error = ?error.raw_os_error(), "team file publication failed");
    match error.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::NotFound => {
            ProjectTeamFileWriteError::InvalidPath
        }
        _ => ProjectTeamFileWriteError::Io,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn publishes_a_missing_team_file_and_preserves_existing_bytes() {
        let scratch = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(scratch.path()).unwrap();
        let bound = BoundProjectRoot::open(root.clone()).unwrap();
        let definition = ProjectTeamDefinition {
            project: ProjectId::new(),
            name: "Windows fixture".to_owned(),
            project_lead_seat_id: None,
            seats: Vec::new(),
            pods: Vec::new(),
            missions: Vec::new(),
        };

        let hash = write(&bound, &definition, None).unwrap();
        let path = root.join(TEAM_DEFINITION_FILE_PATH);
        let initial = fs::read_to_string(&path).unwrap();
        assert_eq!(hash, ContentHash::sha256(initial.as_bytes()));
        assert_eq!(
            read_project_team_file(&bound).status,
            ProjectTeamFileStatus::Found(definition.clone())
        );

        let edited = format!("# User note\n{initial}");
        fs::write(&path, &edited).unwrap();
        assert!(matches!(
            write(&bound, &definition, None),
            Err(ProjectTeamFileWriteError::Conflict)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        let updated_definition = ProjectTeamDefinition {
            name: "Saved team name".to_string(),
            ..definition
        };
        assert!(matches!(
            write(&bound, &updated_definition, Some(&hash)),
            Err(ProjectTeamFileWriteError::Conflict)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        let new_hash = write(
            &bound,
            &updated_definition,
            Some(&ContentHash::sha256(edited.as_bytes())),
        )
        .unwrap();
        let observed = read_project_team_file(&bound);
        assert_eq!(
            observed.status,
            ProjectTeamFileStatus::Found(updated_definition)
        );
        assert_eq!(observed.expected_hash, Some(new_hash));
    }
}
