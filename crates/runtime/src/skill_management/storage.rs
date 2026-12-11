use super::RuntimeError;
use hull_core::ContentHash;
use serde::{Serialize, de::DeserializeOwned};
#[cfg(not(windows))]
use std::fs::OpenOptions;
use std::io::Read;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
#[cfg(unix)]
use std::{io::Write, os::unix::fs::OpenOptionsExt};

const CONFIG_FILE: &str = "skill-sources.json";
pub(super) const CONFIGURATION_BYTE_LIMIT: u64 = 1_048_576;

#[cfg(windows)]
mod windows;

#[cfg(any(unix, windows))]
pub(super) fn current_definition_revision(path: &Path) -> Result<ContentHash, RuntimeError> {
    #[cfg(unix)]
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    #[cfg(unix)]
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    #[cfg(windows)]
    let file = open_windows_skill_definition(super::skill_source_root(path)?, path)?;
    let mut bytes = Vec::new();
    file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()));
    }
    Ok(ContentHash::sha256(&bytes))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn current_definition_revision(path: &Path) -> Result<ContentHash, RuntimeError> {
    Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()))
}
#[cfg(unix)]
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

#[cfg(windows)]
pub(super) fn validate_exact_skill_path(root: &Path, path: &Path) -> Result<(), RuntimeError> {
    open_windows_skill_definition(root, path).map(drop)
}

#[cfg(windows)]
pub(super) fn open_windows_skill_definition(
    root: &Path,
    path: &Path,
) -> Result<fs::File, RuntimeError> {
    let relative = windows_skill_definition_path(root, path)?;
    crate::open_project_file(root, &relative)
        .map_err(|_| RuntimeError::SkillDefinitionChanged(path.to_path_buf()))
}

#[cfg(windows)]
fn windows_skill_definition_path(
    root: &Path,
    path: &Path,
) -> Result<hull_core::ProjectRelativePath, RuntimeError> {
    let changed = || RuntimeError::SkillDefinitionChanged(path.to_path_buf());
    let parent = path.parent().ok_or_else(changed)?;
    if path.file_name().is_none_or(|name| name != "SKILL.md") || parent.parent() != Some(root) {
        return Err(changed());
    }
    let directory = parent
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(changed)?;
    hull_core::ProjectRelativePath::new(format!("{directory}/SKILL.md")).map_err(|_| changed())
}

#[cfg(windows)]
pub(super) fn delete_windows_skill_definition(
    root: &Path,
    path: &Path,
    expected: &ContentHash,
) -> Result<(), RuntimeError> {
    let changed = || RuntimeError::SkillDefinitionChanged(path.to_path_buf());
    let relative = windows_skill_definition_path(root, path)?;
    let bound =
        crate::project_root::BoundProjectRoot::open(root.to_path_buf()).map_err(|_| changed())?;
    match bound.delete_file_matching(&relative, expected) {
        Ok(true) => Ok(()),
        Ok(false) => Err(changed()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::InvalidData
            ) =>
        {
            Err(changed())
        }
        Err(error) => Err(RuntimeError::SkillDefinitionIo(error)),
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn validate_exact_skill_path(_root: &Path, path: &Path) -> Result<(), RuntimeError> {
    Err(RuntimeError::SkillDefinitionChanged(path.to_path_buf()))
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
            Component::Prefix(prefix) => current.push(prefix.as_os_str()),
            Component::RootDir => current.push(component.as_os_str()),
            Component::Normal(part) => {
                current.push(part);
                if fs::symlink_metadata(&current)?.file_type().is_symlink() {
                    return Err(std::io::Error::other("symlink component"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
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

#[cfg(not(windows))]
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
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            let file = options
                .open(path)
                .map_err(RuntimeError::SkillConfigurationIo)?;
            let metadata = file.metadata();
            if !metadata.is_ok_and(|metadata| metadata.is_file()) {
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

#[cfg(windows)]
pub(super) fn read_configuration<T: DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, RuntimeError> {
    windows::read_configuration(path)
}

#[cfg(unix)]
pub(super) fn write_configuration<T: Serialize>(
    path: &Path,
    configuration: &T,
) -> Result<(), RuntimeError> {
    let parent = path
        .parent()
        .ok_or(RuntimeError::SkillConfigurationInvalid)?;
    fs::create_dir_all(parent).map_err(RuntimeError::SkillConfigurationIo)?;
    let bytes = serde_json::to_vec_pretty(configuration)
        .map_err(|_| RuntimeError::SkillConfigurationInvalid)?;
    if bytes.len() as u64 > CONFIGURATION_BYTE_LIMIT {
        return Err(RuntimeError::SkillConfigurationTooLarge);
    }
    let temporary = parent.join(format!(".skills-{}.tmp", uuid::Uuid::now_v7()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(RuntimeError::SkillConfigurationIo)?;
        file.write_all(&bytes)
            .map_err(RuntimeError::SkillConfigurationIo)?;
        file.sync_all()
            .map_err(RuntimeError::SkillConfigurationIo)?;
        if fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        fs::rename(&temporary, path).map_err(RuntimeError::SkillConfigurationIo)?;
        Ok(())
    })();
    if result.is_err()
        && let Err(error) = fs::remove_file(&temporary)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "could not remove temporary skill configuration file");
    }
    result
}

/// Applies one bounded configuration mutation. On Windows the snapshot is read only after
/// acquiring Store's cooperative private-file lock, then kept alive through atomic replacement.
pub(super) fn mutate_configuration<T, R, F>(path: &Path, mutate: F) -> Result<R, RuntimeError>
where
    T: DeserializeOwned + Serialize + Default,
    F: FnOnce(&mut T) -> Result<(R, bool), RuntimeError>,
{
    #[cfg(windows)]
    {
        windows::mutate_configuration(path, mutate)
    }
    #[cfg(unix)]
    {
        let mut configuration = read_configuration(path)?;
        let (result, changed) = mutate(&mut configuration)?;
        if changed {
            write_configuration(path, &configuration)?;
        }
        Ok(result)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, mutate);
        Err(RuntimeError::SkillConfigurationIo(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "persistent skill catalog storage is unavailable on this platform",
        )))
    }
}
