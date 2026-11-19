use super::{
    Runtime, RuntimeError, SkillConfiguration, SkillSourceScope,
    discovery::source_roots,
    storage::{github_repositories_configuration_path, read_configuration, write_configuration},
};
use crate::skills::{
    SkillScope,
    discovery::{self, *},
};
use hull_core::ProjectId;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct GitHubRepositoryConfiguration {
    repositories: Vec<GitHubSkillRepositoryId>,
}

const SUGGESTED_REPOSITORIES: &[(&str, &str, &str)] = &[
    ("anthropics", "skills", "Anthropic-maintained agent skills."),
    (
        "vercel-labs",
        "agent-skills",
        "Vercel-maintained agent skills.",
    ),
];

enum InitialInstallDestination {
    SourceNotAdded,
    DestinationUnavailable,
    Ready(PathBuf),
}

struct InstallCommit {
    candidate: GitHubSkillCandidate,
    destination: GitHubSkillDestination,
    project: Option<ProjectId>,
    project_root: Option<PathBuf>,
    user_root: Option<PathBuf>,
    expected_root: PathBuf,
    repository_path: PathBuf,
    source_path: PathBuf,
    lock: Arc<Mutex<()>>,
    package: discovery::github::VerifiedSkillPackage,
}

impl Runtime {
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
            let mut configuration = read_repository_configuration(&path)?;
            if configuration.repositories.contains(&repository) {
                return Ok(GitHubSkillRepositoryAddOutcome::AlreadyAdded(
                    discovery::github::source_view(repository),
                ));
            }
            configuration.repositories.push(repository.clone());
            write_configuration(&path, &configuration)?;
            Ok(GitHubSkillRepositoryAddOutcome::Added(
                discovery::github::source_view(repository),
            ))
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
            let mut configuration = read_repository_configuration(&path)?;
            let Some(index) = configuration
                .repositories
                .iter()
                .position(|entry| entry == &repository)
            else {
                return Ok(GitHubSkillRepositoryRemoveOutcome::NotAdded);
            };
            configuration.repositories.remove(index);
            write_configuration(&path, &configuration)?;
            Ok(GitHubSkillRepositoryRemoveOutcome::Removed)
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

    /// Revalidates a pinned candidate and atomically installs it under an existing skill source.
    pub async fn install_discovered_github_skill(
        &self,
        candidate: GitHubSkillCandidate,
        destination: GitHubSkillDestination,
    ) -> Result<GitHubSkillInstallOutcome, RuntimeError> {
        if !discovery::github::valid_repository_id(&candidate.repository)
            || candidate.repository.owner != candidate.repository.owner.to_ascii_lowercase()
            || candidate.repository.repo != candidate.repository.repo.to_ascii_lowercase()
            || !discovery::github::safe_git_path(&candidate.skill_path)
        {
            return Ok(GitHubSkillInstallOutcome::Rejected(
                GitHubSkillInstallIssue::CandidateChanged,
            ));
        }
        let expected_root = match self
            .initial_install_destination(&candidate.repository, &destination)
            .await?
        {
            InitialInstallDestination::SourceNotAdded => {
                return Ok(GitHubSkillInstallOutcome::Rejected(
                    GitHubSkillInstallIssue::SourceNotAdded,
                ));
            }
            InitialInstallDestination::DestinationUnavailable => {
                return Ok(GitHubSkillInstallOutcome::Rejected(
                    GitHubSkillInstallIssue::DestinationUnavailable,
                ));
            }
            InitialInstallDestination::Ready(root) => root,
        };
        let package = match discovery::github::prepare_candidate(candidate.clone()).await {
            Ok(package) => package,
            Err(issue) => return Ok(GitHubSkillInstallOutcome::Rejected(issue)),
        };
        self.commit_discovered_candidate(candidate, destination, expected_root, package)
            .await
    }

    async fn initial_install_destination(
        &self,
        repository: &GitHubSkillRepositoryId,
        destination: &GitHubSkillDestination,
    ) -> Result<InitialInstallDestination, RuntimeError> {
        let project = match destination.scope {
            SkillSourceScope::User => None,
            SkillSourceScope::Project(project) => Some(project),
        };
        let (project_root, user_root) = self.management_roots(project).await?;
        let repository_path = github_repositories_configuration_path(&self.inner.artifact_root);
        let source_path = super::configuration_path(&self.inner.artifact_root);
        let lock = Arc::clone(&self.inner.skill_config_lock);
        let repository = repository.clone();
        let destination = destination.clone();
        self.blocking_call(move || {
            let _guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let repositories = read_repository_configuration(&repository_path)?;
            if !repositories.repositories.contains(&repository) {
                return Ok(InitialInstallDestination::SourceNotAdded);
            }
            let configuration: SkillConfiguration = read_configuration(&source_path)?;
            match resolve_destination(
                &destination,
                project,
                project_root.as_deref(),
                user_root.as_deref(),
                &configuration,
            )? {
                Some(root) => Ok(InitialInstallDestination::Ready(root)),
                None => Ok(InitialInstallDestination::DestinationUnavailable),
            }
        })
        .await
    }

    async fn commit_discovered_candidate(
        &self,
        candidate: GitHubSkillCandidate,
        destination: GitHubSkillDestination,
        expected_root: PathBuf,
        package: discovery::github::VerifiedSkillPackage,
    ) -> Result<GitHubSkillInstallOutcome, RuntimeError> {
        let project = match destination.scope {
            SkillSourceScope::User => None,
            SkillSourceScope::Project(project) => Some(project),
        };
        let (project_root, user_root) = self.management_roots(project).await?;
        let request = InstallCommit {
            candidate,
            destination,
            project,
            project_root,
            user_root,
            expected_root,
            repository_path: github_repositories_configuration_path(&self.inner.artifact_root),
            source_path: super::configuration_path(&self.inner.artifact_root),
            lock: Arc::clone(&self.inner.skill_config_lock),
            package,
        };
        self.blocking_call(move || commit_install(request)).await
    }
}

enum InstallCommitValidation<'a> {
    Rejected(GitHubSkillInstallIssue),
    Ready {
        root: PathBuf,
        _guard: MutexGuard<'a, ()>,
    },
}

fn validate_install_commit<'a>(
    request: &InstallCommit,
    lock: &'a Arc<Mutex<()>>,
) -> Result<InstallCommitValidation<'a>, RuntimeError> {
    let guard = lock.lock().map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let repositories = read_repository_configuration(&request.repository_path)?;
    if !repositories
        .repositories
        .contains(&request.candidate.repository)
    {
        return Ok(InstallCommitValidation::Rejected(
            GitHubSkillInstallIssue::SourceNotAdded,
        ));
    }
    if request
        .project_root
        .as_deref()
        .is_some_and(|root| hull_store::validate_project_root(root).is_err())
    {
        return Ok(InstallCommitValidation::Rejected(
            GitHubSkillInstallIssue::DestinationUnavailable,
        ));
    }
    let configuration: SkillConfiguration = read_configuration(&request.source_path)?;
    let Some(root) = resolve_destination(
        &request.destination,
        request.project,
        request.project_root.as_deref(),
        request.user_root.as_deref(),
        &configuration,
    )?
    else {
        return Ok(InstallCommitValidation::Rejected(
            GitHubSkillInstallIssue::DestinationUnavailable,
        ));
    };
    if root != request.expected_root {
        return Ok(InstallCommitValidation::Rejected(
            GitHubSkillInstallIssue::DestinationUnavailable,
        ));
    }
    Ok(InstallCommitValidation::Ready {
        root,
        _guard: guard,
    })
}

fn commit_install(request: InstallCommit) -> Result<GitHubSkillInstallOutcome, RuntimeError> {
    let lock = Arc::clone(&request.lock);
    let (current_root, _guard) = match validate_install_commit(&request, &lock)? {
        InstallCommitValidation::Rejected(issue) => {
            return Ok(GitHubSkillInstallOutcome::Rejected(issue));
        }
        InstallCommitValidation::Ready { root, _guard } => (root, _guard),
    };
    let Some(target_name) = request
        .candidate
        .skill_path
        .rsplit('/')
        .next()
        .filter(|name| discovery::github::safe_git_path(name))
    else {
        return Ok(GitHubSkillInstallOutcome::Rejected(
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    };
    let target_path = current_root.join(target_name);
    match discovery::install::install_package(&current_root, &request.candidate, request.package) {
        Ok(path) => Ok(GitHubSkillInstallOutcome::Installed {
            source_id: request.destination.source_id,
            path,
            commit_sha: request.candidate.commit_sha,
            skill_path: request.candidate.skill_path,
        }),
        Err(discovery::install::PackageInstallError::Conflict) => {
            Ok(GitHubSkillInstallOutcome::Conflict { path: target_path })
        }
        Err(discovery::install::PackageInstallError::AtomicNoReplaceUnsupported) => {
            Ok(GitHubSkillInstallOutcome::Rejected(
                GitHubSkillInstallIssue::AtomicNoReplaceUnsupported,
            ))
        }
        Err(discovery::install::PackageInstallError::UnsafePackage) => Ok(
            GitHubSkillInstallOutcome::Rejected(GitHubSkillInstallIssue::UnsafePackage),
        ),
        Err(discovery::install::PackageInstallError::DestinationUnavailable) => Ok(
            GitHubSkillInstallOutcome::Rejected(GitHubSkillInstallIssue::DestinationUnavailable),
        ),
        Err(discovery::install::PackageInstallError::FilesystemFailure) => Ok(
            GitHubSkillInstallOutcome::Rejected(GitHubSkillInstallIssue::FilesystemFailure),
        ),
    }
}

fn read_repository_configuration(
    path: &Path,
) -> Result<GitHubRepositoryConfiguration, RuntimeError> {
    let configuration: GitHubRepositoryConfiguration = read_configuration(path)?;
    let mut unique = std::collections::HashSet::new();
    if configuration.repositories.iter().any(|repository| {
        !discovery::github::valid_repository_id(repository)
            || repository.owner != repository.owner.to_ascii_lowercase()
            || repository.repo != repository.repo.to_ascii_lowercase()
            || !unique.insert(repository.clone())
    }) {
        return Err(RuntimeError::SkillConfigurationInvalid);
    }
    Ok(configuration)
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
    let canonical =
        std::fs::canonicalize(&root.path).map_err(|_| RuntimeError::SkillSourceUnavailable)?;
    if canonical != root.path {
        return Ok(None);
    }
    Ok(Some(canonical))
}
