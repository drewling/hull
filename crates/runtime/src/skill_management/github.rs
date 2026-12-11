use super::{
    Runtime, RuntimeError, SkillConfiguration, SkillSourceScope,
    discovery::source_roots,
    storage::{
        github_repositories_configuration_path, github_skill_agent_install_configuration_path,
        mutate_configuration, read_configuration,
    },
};
use crate::skills::{
    SkillScope,
    discovery::{self, *},
};
use hull_core::ProjectId;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

mod install;
mod update;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct GitHubRepositoryConfiguration {
    repositories: Vec<GitHubSkillRepositoryId>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct GitHubSkillAgentInstallConfiguration {
    enabled: bool,
}

const SUGGESTED_REPOSITORIES: &[(&str, &str, &str)] = &[
    ("anthropics", "skills", "Anthropic-maintained agent skills."),
    (
        "vercel-labs",
        "agent-skills",
        "Vercel-maintained agent skills.",
    ),
];

impl Runtime {
    /// Reads the default-off preference for the shared agent skill install tool.
    pub async fn github_skill_agent_install_enabled(&self) -> Result<bool, RuntimeError> {
        let path = github_skill_agent_install_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            Ok(read_configuration::<GitHubSkillAgentInstallConfiguration>(&path)?.enabled)
        })
        .await
    }

    /// Persists whether agents may install skills from user-added repositories.
    pub async fn set_github_skill_agent_install_enabled(
        &self,
        enabled: bool,
    ) -> Result<(), RuntimeError> {
        let path = github_skill_agent_install_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            mutate_configuration::<GitHubSkillAgentInstallConfiguration, _, _>(
                &path,
                |configuration| {
                    let changed = configuration.enabled != enabled;
                    configuration.enabled = enabled;
                    Ok(((), changed))
                },
            )
        })
        .await
    }

    /// Lists user-added public GitHub sources and unpersisted repository suggestions.
    pub async fn github_skill_repositories(&self) -> Result<GitHubSkillRepositories, RuntimeError> {
        let path = github_repositories_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let configuration = read_repository_configuration(&path)?;
            Ok(GitHubSkillRepositories {
                sources: configuration
                    .repositories
                    .into_iter()
                    .map(discovery::github::source_view)
                    .collect(),
                suggestions: SUGGESTED_REPOSITORIES
                    .iter()
                    .map(
                        |(owner, repo, description)| GitHubSkillRepositorySuggestion {
                            id: GitHubSkillRepositoryId {
                                owner: (*owner).to_owned(),
                                repo: (*repo).to_owned(),
                            },
                            description: (*description).to_owned(),
                        },
                    )
                    .collect(),
            })
        })
        .await
    }

    /// Persists one strictly parsed public GitHub repository. Scanning is a separate explicit call.
    pub async fn add_github_skill_repository(
        &self,
        input: String,
    ) -> Result<GitHubSkillRepositoryAddOutcome, RuntimeError> {
        let Some(repository) = discovery::github::parse_repository_input(&input) else {
            return Ok(GitHubSkillRepositoryAddOutcome::InvalidInput);
        };
        let path = github_repositories_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            mutate_configuration::<GitHubRepositoryConfiguration, _, _>(&path, |configuration| {
                validate_repository_configuration(configuration)?;
                if configuration.repositories.contains(&repository) {
                    return Ok((
                        GitHubSkillRepositoryAddOutcome::AlreadyAdded(
                            discovery::github::source_view(repository),
                        ),
                        false,
                    ));
                }
                configuration.repositories.push(repository.clone());
                Ok((
                    GitHubSkillRepositoryAddOutcome::Added(discovery::github::source_view(
                        repository,
                    )),
                    true,
                ))
            })
        })
        .await
    }

    /// Removes only the persisted repository registration; installed files are never changed.
    pub async fn remove_github_skill_repository(
        &self,
        repository: GitHubSkillRepositoryId,
    ) -> Result<GitHubSkillRepositoryRemoveOutcome, RuntimeError> {
        if !discovery::github::valid_repository_id(&repository)
            || repository.owner != repository.owner.to_ascii_lowercase()
            || repository.repo != repository.repo.to_ascii_lowercase()
        {
            return Ok(GitHubSkillRepositoryRemoveOutcome::InvalidId);
        }
        let path = github_repositories_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            mutate_configuration::<GitHubRepositoryConfiguration, _, _>(&path, |configuration| {
                validate_repository_configuration(configuration)?;
                let Some(index) = configuration
                    .repositories
                    .iter()
                    .position(|entry| entry == &repository)
                else {
                    return Ok((GitHubSkillRepositoryRemoveOutcome::NotAdded, false));
                };
                configuration.repositories.remove(index);
                Ok((GitHubSkillRepositoryRemoveOutcome::Removed, true))
            })
        })
        .await
    }

    /// Scans one previously added repository. This call never registers a source implicitly.
    pub async fn scan_github_skill_repository(
        &self,
        repository: GitHubSkillRepositoryId,
    ) -> Result<GitHubSkillScan, RuntimeError> {
        if !discovery::github::valid_repository_id(&repository)
            || repository.owner != repository.owner.to_ascii_lowercase()
            || repository.repo != repository.repo.to_ascii_lowercase()
        {
            return Err(RuntimeError::SkillConfigurationInvalid);
        }
        let path = github_repositories_configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        let repository_to_check = repository.clone();
        let added = self
            .blocking_call(move || {
                let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
                let configuration = read_repository_configuration(&path)?;
                Ok(configuration.repositories.contains(&repository_to_check))
            })
            .await?;
        if !added {
            return Ok(GitHubSkillScan {
                repository: discovery::github::source_view(repository),
                status: GitHubSkillScanStatus::Incomplete(GitHubSkillScanIssue::SourceNotAdded),
                candidates: Vec::new(),
            });
        }
        Ok(discovery::github::scan_repository(repository).await)
    }
}

fn read_repository_configuration(
    path: &Path,
) -> Result<GitHubRepositoryConfiguration, RuntimeError> {
    let configuration: GitHubRepositoryConfiguration = read_configuration(path)?;
    validate_repository_configuration(&configuration)?;
    Ok(configuration)
}

fn validate_repository_configuration(
    configuration: &GitHubRepositoryConfiguration,
) -> Result<(), RuntimeError> {
    let mut unique = std::collections::HashSet::new();
    if configuration.repositories.iter().any(|repository| {
        !discovery::github::valid_repository_id(repository)
            || repository.owner != repository.owner.to_ascii_lowercase()
            || repository.repo != repository.repo.to_ascii_lowercase()
            || !unique.insert(repository.clone())
    }) {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    Ok(())
}

fn resolve_destination(
    destination: &GitHubSkillDestination,
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> Result<Option<PathBuf>, RuntimeError> {
    if matches!(destination.scope, SkillSourceScope::Project(id) if Some(id) != project) {
        return Ok(None);
    }
    let root = source_roots(project, project_root, user_root, configuration)
        .into_iter()
        .find(|root| {
            root.id == destination.source_id
                && match destination.scope {
                    SkillSourceScope::User => root.scope == SkillScope::User,
                    SkillSourceScope::Project(_) => root.scope == SkillScope::Project,
                }
        });
    let Some(root) = root else {
        return Ok(None);
    };
    if !root.path.is_dir() {
        return Ok(None);
    }
    let Ok(canonical) = std::fs::canonicalize(&root.path) else {
        return Ok(None);
    };
    if canonical != root.path {
        return Ok(None);
    }
    Ok(Some(canonical))
}

#[cfg(test)]
mod tests {
    use super::{GitHubRepositoryConfiguration, Runtime, github_repositories_configuration_path};
    use crate::{ShutdownMode, skills::discovery::GitHubSkillRepositoryId};
    use hull_providers::Route;
    use hull_store::Store;
    use std::fs;
    use tempfile::TempDir;

    #[tokio::test]
    async fn agent_install_preference_defaults_off_and_persists_across_runtime_reopen() {
        let scratch = TempDir::new().unwrap();
        let profile = scratch.path().join("profile");
        let _guard = crate::prepare_data_root(&profile).unwrap();
        let store_path = profile.join("hull.sqlite");
        let artifact_root = profile.join("artifacts");
        let runtime = Runtime::new(
            Store::open(&store_path).unwrap(),
            artifact_root.clone(),
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();
        assert!(!runtime.github_skill_agent_install_enabled().await.unwrap());
        runtime
            .set_github_skill_agent_install_enabled(true)
            .await
            .unwrap();
        assert!(runtime.github_skill_agent_install_enabled().await.unwrap());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);

        let reopened = Runtime::new(
            Store::open(&store_path).unwrap(),
            artifact_root,
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();
        assert!(reopened.github_skill_agent_install_enabled().await.unwrap());
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn invalid_agent_install_preference_is_preserved_when_a_toggle_write_fails() {
        let scratch = TempDir::new().unwrap();
        let profile = scratch.path().join("profile");
        let _guard = crate::prepare_data_root(&profile).unwrap();
        let artifact_root = profile.join("artifacts");
        let path = super::github_skill_agent_install_configuration_path(&artifact_root);
        let invalid = b"{invalid";
        fs::write(&path, invalid).unwrap();
        let runtime = Runtime::new(
            Store::open(profile.join("hull.sqlite")).unwrap(),
            artifact_root,
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();

        assert!(matches!(
            runtime.set_github_skill_agent_install_enabled(true).await,
            Err(crate::RuntimeError::SkillConfigurationInvalid)
        ));
        assert_eq!(fs::read(&path).unwrap(), invalid);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn repository_add_over_limit_preserves_the_last_readable_configuration() {
        let scratch = TempDir::new().unwrap();
        let profile = scratch.path().join("profile");
        let _guard = crate::prepare_data_root(&profile).unwrap();
        let artifact_root = profile.join("artifacts");
        let runtime = Runtime::new(
            Store::open(profile.join("hull.sqlite")).unwrap(),
            artifact_root.clone(),
            Vec::<Route>::new(),
            Vec::new(),
        )
        .unwrap();
        let count = max_repository_count_under_limit();
        let repositories = repository_ids(count);
        let configuration = GitHubRepositoryConfiguration { repositories };
        let bytes = serde_json::to_vec_pretty(&configuration).unwrap();
        let next = repository_id(count);
        let next_configuration = GitHubRepositoryConfiguration {
            repositories: [configuration.repositories.clone(), vec![next.clone()]].concat(),
        };
        assert!(bytes.len() as u64 <= super::super::storage::CONFIGURATION_BYTE_LIMIT);
        assert!(
            serde_json::to_vec_pretty(&next_configuration)
                .unwrap()
                .len() as u64
                > super::super::storage::CONFIGURATION_BYTE_LIMIT
        );

        let config_path = github_repositories_configuration_path(&artifact_root);
        super::super::storage::mutate_configuration::<GitHubRepositoryConfiguration, _, _>(
            &config_path,
            |current| {
                *current = configuration;
                Ok(((), true))
            },
        )
        .unwrap();
        let result = runtime
            .add_github_skill_repository(format!("{}/{}", next.owner, next.repo))
            .await;
        assert!(matches!(
            result,
            Err(crate::RuntimeError::SkillConfigurationTooLarge)
        ));
        assert_eq!(fs::read(&config_path).unwrap(), bytes);
        assert_eq!(
            runtime
                .github_skill_repositories()
                .await
                .unwrap()
                .sources
                .len(),
            count
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    fn max_repository_count_under_limit() -> usize {
        let limit = super::super::storage::CONFIGURATION_BYTE_LIMIT as usize;
        let mut low = 0;
        let mut high = limit / 16;
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if serialized_configuration_size(middle) <= limit {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }

    fn serialized_configuration_size(count: usize) -> usize {
        serde_json::to_vec_pretty(&GitHubRepositoryConfiguration {
            repositories: repository_ids(count),
        })
        .unwrap()
        .len()
    }

    fn repository_ids(count: usize) -> Vec<GitHubSkillRepositoryId> {
        (0..count).map(repository_id).collect()
    }

    fn repository_id(index: usize) -> GitHubSkillRepositoryId {
        GitHubSkillRepositoryId {
            owner: format!("u{index:038}"),
            repo: "r".repeat(100),
        }
    }
}
