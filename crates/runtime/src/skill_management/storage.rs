use super::RuntimeError;
use hull_core::ContentHash;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

const CONFIG_FILE: &str = "skill-sources.json";
pub(super) const CONFIGURATION_BYTE_LIMIT: u64 = 1_048_576;

pub(super) fn current_definition_revision(path: &Path) -> Result<ContentHash, RuntimeError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    Ok(ContentHash::sha256(&bytes))
}

pub(super) fn validate_exact_skill_path(root: &Path, path: &Path) -> Result<(), RuntimeError> {
    if path.file_name().is_none_or(|name| name != "SKILL.md")
        || path.parent().and_then(Path::parent) != Some(root)
        || reject_symlink_components(path).is_err()
    {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    let canonical_path = fs::canonicalize(path)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if canonical_root != root
        || canonical_path != path
        || !fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
    {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    Ok(())
}

pub(super) fn validate_selected_root(path: &Path) -> Result<PathBuf, RuntimeError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| RuntimeError::SkillSourceUnavailable)?
            .join(path)
    };
    let canonical =
        fs::canonicalize(&absolute).map_err(|_| RuntimeError::SkillSourceUnavailable)?;
    if !fs::metadata(&canonical).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(RuntimeError::SkillSourceUnavailable);
    }
    Ok(canonical)
}

fn reject_symlink_components(path: &Path) -> Result<(), std::io::Error> {
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => current.push("/"),
            Component::Normal(part) => {
                current.push(part);
                if fs::symlink_metadata(&current)?.file_type().is_symlink() {
                    return Err(std::io::Error::other("symlink component"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => {
                return Err(std::io::Error::other("non-canonical path"));
            }
        }
    }
    Ok(())
}

pub(crate) fn configuration_path(artifact_root: &Path) -> PathBuf {
    artifact_root
        .parent()
        .unwrap_or(artifact_root)
        .join(CONFIG_FILE)
}

pub(super) fn github_repositories_configuration_path(artifact_root: &Path) -> PathBuf {
    artifact_root
        .parent()
        .unwrap_or(artifact_root)
        .join("github-skill-sources.json")
}

pub(super) fn github_skill_agent_install_configuration_path(artifact_root: &Path) -> PathBuf {
    artifact_root
        .parent()
        .unwrap_or(artifact_root)
        .join("github-skill-agent-install.json")
}

pub(super) fn read_configuration<T: DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, RuntimeError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(RuntimeError::SkillConfigurationIo(error)),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(RuntimeError::SkillConfigurationInvalid)
        }
        Ok(_) => {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)
                .map_err(RuntimeError::SkillConfigurationIo)?;
            if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
                return Err(RuntimeError::SkillConfigurationInvalid);
            }
            let mut bytes = Vec::new();
            file.take(CONFIGURATION_BYTE_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(RuntimeError::SkillConfigurationIo)?;
            if bytes.len() as u64 > CONFIGURATION_BYTE_LIMIT {
                return Err(RuntimeError::SkillConfigurationInvalid);
            }
            serde_json::from_slice(&bytes).map_err(|_| RuntimeError::SkillConfigurationInvalid)
        }
    }
}

pub(super) fn write_configuration<T: Serialize>(
    path: &Path,
    configuration: &T,
) -> Result<(), RuntimeError> {
    path.parent()
        .ok_or(RuntimeError::SkillConfigurationInvalid)?;
    let bytes = serde_json::to_vec_pretty(configuration)
        .map_err(|_| RuntimeError::SkillConfigurationInvalid)?;
    if bytes.len() as u64 > CONFIGURATION_BYTE_LIMIT {
        return Err(RuntimeError::SkillConfigurationTooLarge);
    }
    if fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    crate::host_config::write_atomically_checked(path, &bytes, || {
        if fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
        {
            return Err(std::io::Error::other("unsafe skill configuration"));
        }
        Ok(())
    })
    .map_err(RuntimeError::SkillConfigurationIo)
}

#[cfg(test)]
mod tests {
    use super::{read_configuration, write_configuration};
    use std::collections::BTreeMap;

    #[test]
    fn configuration_write_reloads_the_saved_settings() {
        let scratch = tempfile::TempDir::new().unwrap();
        let path = scratch.path().join("skill-sources.json");
        let mut settings = BTreeMap::new();
        settings.insert(
            "source".to_owned(),
            "https://example.test/skills".to_owned(),
        );

        write_configuration(&path, &settings).unwrap();

        assert_eq!(
            read_configuration::<BTreeMap<String, String>>(&path).unwrap(),
            settings
        );
    }
}
