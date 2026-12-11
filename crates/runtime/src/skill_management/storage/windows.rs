//! Windows storage adapter for skill-catalog preferences.
//!
//! Every mutation owns this file lock before it reads the configuration. The bounded snapshot
//! stays alive until replace returns, so separate Runtime instances cannot publish stale JSON.

use super::{CONFIGURATION_BYTE_LIMIT, RuntimeError};
use hull_store::{
    DataRootGuard, PrivateDataFile, PrivateDataFileLock, PrivateDataFileSnapshot, prepare_data_root,
};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;

struct BoundConfigurationFile {
    _root_guard: DataRootGuard,
    file: PrivateDataFile,
    lock_leaf: String,
}

impl BoundConfigurationFile {
    fn new(path: &Path) -> Result<Self, RuntimeError> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let leaf = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(RuntimeError::SkillConfigurationInvalid)?;
        let root_guard = prepare_data_root(parent).map_err(RuntimeError::SkillConfigurationIo)?;
        let root = root_guard
            .try_clone_directory()
            .map_err(RuntimeError::SkillConfigurationIo)?;
        let file = PrivateDataFile::new(&root, leaf).map_err(RuntimeError::SkillConfigurationIo)?;
        Ok(Self {
            _root_guard: root_guard,
            file,
            lock_leaf: format!(".{leaf}.lock"),
        })
    }

    fn lock(&self) -> Result<PrivateDataFileLock, RuntimeError> {
        self.file
            .lock(&self.lock_leaf)
            .map_err(RuntimeError::SkillConfigurationIo)
    }

    fn snapshot(&self) -> Result<PrivateDataFileSnapshot, RuntimeError> {
        self.file
            .load(CONFIGURATION_BYTE_LIMIT as usize)
            .map_err(configuration_read_error)
    }
}

pub(super) fn read_configuration<T: DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, RuntimeError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(RuntimeError::SkillConfigurationIo(error)),
        Ok(_) => {}
    }
    let bound = BoundConfigurationFile::new(path)?;
    let snapshot = bound.snapshot()?;
    decode(snapshot.bytes())
}

pub(super) fn mutate_configuration<T, R>(
    path: &Path,
    mutate: impl FnOnce(&mut T) -> Result<(R, bool), RuntimeError>,
) -> Result<R, RuntimeError>
where
    T: DeserializeOwned + Serialize + Default,
{
    let bound = BoundConfigurationFile::new(path)?;
    let lock = bound.lock()?;
    let snapshot = lock
        .snapshot(CONFIGURATION_BYTE_LIMIT as usize)
        .map_err(configuration_read_error)?;
    let mut configuration = decode(snapshot.bytes())?;
    let (result, changed) = mutate(&mut configuration)?;
    if !changed {
        return Ok(result);
    }
    let bytes = encode(&configuration)?;
    lock.replace(&snapshot, &bytes)
        .map_err(RuntimeError::SkillConfigurationIo)?;
    Ok(result)
}

fn decode<T: DeserializeOwned + Default>(bytes: Option<&[u8]>) -> Result<T, RuntimeError> {
    match bytes {
        None => Ok(T::default()),
        Some(bytes) => {
            serde_json::from_slice(bytes).map_err(|_| RuntimeError::SkillConfigurationInvalid)
        }
    }
}

fn configuration_read_error(error: std::io::Error) -> RuntimeError {
    if error.kind() == std::io::ErrorKind::InvalidData {
        RuntimeError::SkillConfigurationInvalid
    } else {
        RuntimeError::SkillConfigurationIo(error)
    }
}

fn encode<T: Serialize>(configuration: &T) -> Result<Vec<u8>, RuntimeError> {
    let bytes = serde_json::to_vec_pretty(configuration)
        .map_err(|_| RuntimeError::SkillConfigurationInvalid)?;
    if bytes.len() as u64 > CONFIGURATION_BYTE_LIMIT {
        return Err(RuntimeError::SkillConfigurationTooLarge);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{PrivateDataFile, mutate_configuration};
    use crate::RuntimeError;
    use serde::{Deserialize, Serialize};
    use std::{
        fs,
        sync::{Arc, Barrier},
        thread,
    };
    use tempfile::TempDir;

    #[derive(Clone, Debug, Default, Deserialize, Serialize)]
    struct Settings {
        values: Vec<String>,
        enabled: bool,
    }

    fn config_path(temp: &TempDir) -> std::path::PathBuf {
        temp.path().join("settings/skill-sources.json")
    }

    fn write_private_fixture(path: &std::path::Path, bytes: &[u8]) {
        let guard = super::prepare_data_root(path.parent().unwrap()).unwrap();
        let directory = guard.try_clone_directory().unwrap();
        let file =
            PrivateDataFile::new(&directory, path.file_name().unwrap().to_str().unwrap()).unwrap();
        let lock = file.lock("fixture.lock").unwrap();
        let snapshot = lock.snapshot(1).unwrap();
        lock.replace(&snapshot, bytes).unwrap();
    }

    #[test]
    fn missing_file_noop_does_not_publish_an_empty_settings_file() {
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        mutate_configuration::<Settings, _>(&path, |_| Ok(((), false))).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn reading_an_absent_configuration_does_not_create_its_parent() {
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        let settings: Settings = super::read_configuration(&path).unwrap();
        assert!(settings.values.is_empty());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn concurrent_mutations_from_independent_handles_do_not_lose_updates() {
        const WRITERS: usize = 8;
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        let barrier = Arc::new(Barrier::new(WRITERS));
        let workers: Vec<_> = (0..WRITERS)
            .map(|index| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    mutate_configuration::<Settings, _>(&path, |settings| {
                        settings.values.push(format!("writer-{index}"));
                        Ok(((), true))
                    })
                    .unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let settings: Settings = super::read_configuration(&path).unwrap();
        assert_eq!(settings.values.len(), WRITERS);
        for index in 0..WRITERS {
            assert!(settings.values.contains(&format!("writer-{index}")));
        }
    }

    #[test]
    fn corrupt_configuration_bytes_survive_a_mutation_attempt() {
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        let corrupt = b"{ deliberately invalid";
        write_private_fixture(&path, corrupt);
        let result = mutate_configuration::<Settings, _>(&path, |settings| {
            settings.enabled = true;
            Ok(((), true))
        });
        assert!(matches!(
            result,
            Err(RuntimeError::SkillConfigurationInvalid)
        ));
        assert_eq!(fs::read(&path).unwrap(), corrupt);
    }

    #[test]
    fn oversize_mutation_preserves_previous_configuration_bytes() {
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        mutate_configuration::<Settings, _>(&path, |settings| {
            settings.values.push("original".into());
            Ok(((), true))
        })
        .unwrap();
        let before = fs::read(&path).unwrap();
        let result = mutate_configuration::<Settings, _>(&path, |settings| {
            settings.values.push("x".repeat(1_048_576));
            Ok(((), true))
        });
        assert!(matches!(
            result,
            Err(RuntimeError::SkillConfigurationTooLarge)
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn oversize_existing_configuration_keeps_the_existing_invalid_read_result() {
        let temp = TempDir::new().unwrap();
        let path = config_path(&temp);
        let bytes = vec![b' '; 1_048_577];
        write_private_fixture(&path, &bytes);
        let result = mutate_configuration::<Settings, _>(&path, |settings| {
            settings.enabled = true;
            Ok(((), true))
        });
        assert!(matches!(
            result,
            Err(RuntimeError::SkillConfigurationInvalid)
        ));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn registered_source_and_disabled_skill_survive_runtime_reopen() {
        use crate::{Runtime, ShutdownMode, SkillDefinitionStatus, SkillSourceScope};

        let temp = TempDir::new().unwrap();
        let profile = temp.path().join("profile");
        let _guard = super::prepare_data_root(&profile).unwrap();
        let source = temp.path().join("local-skills");
        let skill = source.join("release-review/SKILL.md");
        fs::create_dir_all(skill.parent().unwrap()).unwrap();
        fs::write(
            &skill,
            "---\nname: release-review\ndescription: Review a local release\n---\nRead the release notes.",
        )
        .unwrap();
        let runtime = Runtime::open_local(&profile).await.unwrap();
        let registered = runtime
            .register_skill_source(SkillSourceScope::User, &source)
            .await
            .unwrap();
        let definition = runtime
            .skill_management_snapshot(None)
            .await
            .unwrap()
            .definitions
            .into_iter()
            .find(|definition| definition.source_id == registered.id)
            .unwrap();
        let initial_bytes = fs::read(&skill).unwrap();
        fs::write(&skill, [initial_bytes.as_slice(), b" Changed."].concat()).unwrap();
        assert!(matches!(
            runtime
                .set_skill_definition_enabled(
                    None,
                    definition.identity.clone(),
                    definition.revision.clone(),
                    false,
                )
                .await,
            Err(RuntimeError::SkillDefinitionChanged(_))
        ));
        fs::write(&skill, initial_bytes).unwrap();
        runtime
            .set_skill_definition_enabled(None, definition.identity, definition.revision, false)
            .await
            .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);

        let reopened = Runtime::open_local(&profile).await.unwrap();
        let snapshot = reopened.skill_management_snapshot(None).await.unwrap();
        assert!(
            snapshot
                .sources
                .iter()
                .any(|source| source.id == registered.id)
        );
        let definition = snapshot
            .definitions
            .into_iter()
            .find(|definition| definition.source_id == registered.id)
            .unwrap();
        assert_eq!(definition.status, SkillDefinitionStatus::Disabled);
        let loaded = reopened
            .read_skill_definition(None, definition.identity, definition.revision)
            .await
            .unwrap();
        assert_eq!(loaded.body, "Read the release notes.");
        reopened
            .unregister_skill_source(registered.id.clone())
            .await
            .unwrap();
        let snapshot = reopened.skill_management_snapshot(None).await.unwrap();
        assert!(
            snapshot
                .sources
                .iter()
                .all(|source| source.id != registered.id)
        );
        assert!(skill.is_file());
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
