use super::{
    Runtime, RuntimeError, SkillConfiguration, SkillSourceScope,
    github_repositories_configuration_path, read_configuration, read_repository_configuration,
    resolve_destination,
};
use crate::skills::discovery::{self, *};
use hull_core::ProjectId;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

struct InstallContext {
    project: Option<ProjectId>,
    project_root: Option<PathBuf>,
    user_root: Option<PathBuf>,
    repository_path: PathBuf,
    source_path: PathBuf,
    lock: Arc<Mutex<()>>,
}

struct InstallPreviewRequest {
    candidate: GitHubSkillCandidate,
    destination: GitHubSkillDestination,
    context: InstallContext,
}

struct PreviewValidationRequest {
    preview: GitHubSkillInstallPreview,
    context: InstallContext,
}

struct InstallCommit {
    preview: GitHubSkillInstallPreview,
    context: InstallContext,
    package: discovery::github::VerifiedSkillPackage,
}

impl Runtime {
    /// Resolves the exact no-write install target and mints a binding for the later install call.
    pub async fn preview_discovered_github_skill_install(
        &self,
        candidate: GitHubSkillCandidate,
        destination: GitHubSkillDestination,
    ) -> Result<GitHubSkillInstallPreviewOutcome, RuntimeError> {
        if discovery::github::validate_install_candidate(&candidate).is_err() {
            return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
                GitHubSkillInstallIssue::CandidateChanged,
            ));
        }
        let context = match self.install_context(destination.scope).await {
            Ok(context) => context,
            Err(RuntimeError::ProjectRootChanged) => {
                return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
                    GitHubSkillInstallIssue::DestinationUnavailable,
                ));
            }
            Err(error) => return Err(error),
        };
        let request = InstallPreviewRequest {
            candidate,
            destination,
            context,
        };
        self.blocking_call(move || build_install_preview(request))
            .await
    }

    /// Revalidates and installs only the candidate and target bound by a Runtime preview.
    pub async fn install_discovered_github_skill(
        &self,
        preview: GitHubSkillInstallPreview,
    ) -> Result<GitHubSkillInstallOutcome, RuntimeError> {
        let context = match self.install_context(preview.destination.scope).await {
            Ok(context) => context,
            Err(RuntimeError::ProjectRootChanged) => {
                return Ok(GitHubSkillInstallOutcome::Rejected(
                    GitHubSkillInstallIssue::DestinationChanged,
                ));
            }
            Err(error) => return Err(error),
        };
        let outcome = self
            .blocking_call(move || validate_preview(PreviewValidationRequest { preview, context }))
            .await?;
        let preview = match outcome {
            GitHubSkillInstallPreviewOutcome::Ready(preview) => preview,
            GitHubSkillInstallPreviewOutcome::Conflict { target_path, .. } => {
                return Ok(GitHubSkillInstallOutcome::Conflict { path: target_path });
            }
            GitHubSkillInstallPreviewOutcome::Rejected(issue) => {
                return Ok(GitHubSkillInstallOutcome::Rejected(issue));
            }
        };
        let package = match discovery::github::prepare_candidate((*preview.candidate).clone()).await
        {
            Ok(package) => package,
            Err(issue) => return Ok(GitHubSkillInstallOutcome::Rejected(issue)),
        };
        let context = match self.install_context(preview.destination.scope).await {
            Ok(context) => context,
            Err(RuntimeError::ProjectRootChanged) => {
                return Ok(GitHubSkillInstallOutcome::Rejected(
                    GitHubSkillInstallIssue::DestinationChanged,
                ));
            }
            Err(error) => return Err(error),
        };
        let request = InstallCommit {
            preview,
            context,
            package,
        };
        self.blocking_call(move || commit_install(request)).await
    }

    async fn install_context(
        &self,
        scope: SkillSourceScope,
    ) -> Result<InstallContext, RuntimeError> {
        let project = match scope {
            SkillSourceScope::User => None,
            SkillSourceScope::Project(project) => Some(project),
        };
        let (project_root, user_root) = self.management_roots(project).await?;
        Ok(InstallContext {
            project,
            project_root,
            user_root,
            repository_path: github_repositories_configuration_path(&self.inner.artifact_root),
            source_path: super::super::configuration_path(&self.inner.artifact_root),
            lock: Arc::clone(&self.inner.skill_config_lock),
        })
    }
}

enum PreviewDestinationValidation {
    Ready(PathBuf),
    Conflict(PathBuf),
    Rejected(GitHubSkillInstallIssue),
}

enum InstallCommitValidation<'a> {
    Rejected(GitHubSkillInstallIssue),
    Conflict(PathBuf),
    Ready {
        root: PathBuf,
        _guard: MutexGuard<'a, ()>,
    },
}

fn build_install_preview(
    request: InstallPreviewRequest,
) -> Result<GitHubSkillInstallPreviewOutcome, RuntimeError> {
    let _guard = request
        .context
        .lock
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let repositories = read_repository_configuration(&request.context.repository_path)?;
    if !repositories
        .repositories
        .contains(&request.candidate.repository)
    {
        return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
            GitHubSkillInstallIssue::SourceNotAdded,
        ));
    }
    if request
        .context
        .project_root
        .as_deref()
        .is_some_and(|root| hull_store::validate_project_root(root).is_err())
    {
        return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
            GitHubSkillInstallIssue::DestinationUnavailable,
        ));
    }
    let configuration: SkillConfiguration = read_configuration(&request.context.source_path)?;
    let Some(root) = resolve_destination(
        &request.destination,
        request.context.project,
        request.context.project_root.as_deref(),
        request.context.user_root.as_deref(),
        &configuration,
    )?
    else {
        return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
            GitHubSkillInstallIssue::DestinationUnavailable,
        ));
    };
    let target_name = match candidate_target_name(&request.candidate) {
        Ok(name) => name,
        Err(issue) => return Ok(GitHubSkillInstallPreviewOutcome::Rejected(issue)),
    };
    let target_path = root.join(target_name);
    match discovery::install::inspect_install_target(&root, target_name) {
        Ok((_, true)) => Ok(GitHubSkillInstallPreviewOutcome::Conflict {
            source_root: root,
            target_path,
        }),
        Ok((root_identity, false)) => Ok(GitHubSkillInstallPreviewOutcome::Ready(
            GitHubSkillInstallPreview {
                candidate: Box::new(request.candidate),
                destination: request.destination,
                source_root: root,
                target_path,
                root_identity,
            },
        )),
        Err(error) => Ok(GitHubSkillInstallPreviewOutcome::Rejected(
            package_install_issue(error),
        )),
    }
}

fn validate_preview(
    request: PreviewValidationRequest,
) -> Result<GitHubSkillInstallPreviewOutcome, RuntimeError> {
    let _guard = request
        .context
        .lock
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let repositories = read_repository_configuration(&request.context.repository_path)?;
    if !repositories
        .repositories
        .contains(&request.preview.candidate.repository)
    {
        return Ok(GitHubSkillInstallPreviewOutcome::Rejected(
            GitHubSkillInstallIssue::SourceNotAdded,
        ));
    }
    let configuration: SkillConfiguration = read_configuration(&request.context.source_path)?;
    let validation = validate_preview_destination(
        &request.preview,
        request.context.project,
        request.context.project_root.as_deref(),
        request.context.user_root.as_deref(),
        &configuration,
    )?;
    preview_validation_outcome(request.preview, validation)
}

fn preview_validation_outcome(
    preview: GitHubSkillInstallPreview,
    validation: PreviewDestinationValidation,
) -> Result<GitHubSkillInstallPreviewOutcome, RuntimeError> {
    match validation {
        PreviewDestinationValidation::Ready(_) => {
            Ok(GitHubSkillInstallPreviewOutcome::Ready(preview))
        }
        PreviewDestinationValidation::Conflict(target_path) => {
            Ok(GitHubSkillInstallPreviewOutcome::Conflict {
                source_root: preview.source_root,
                target_path,
            })
        }
        PreviewDestinationValidation::Rejected(issue) => {
            Ok(GitHubSkillInstallPreviewOutcome::Rejected(issue))
        }
    }
}

fn validate_preview_destination(
    preview: &GitHubSkillInstallPreview,
    project: Option<ProjectId>,
    project_root: Option<&Path>,
    user_root: Option<&Path>,
    configuration: &SkillConfiguration,
) -> Result<PreviewDestinationValidation, RuntimeError> {
    if project_root.is_some_and(|root| hull_store::validate_project_root(root).is_err()) {
        return Ok(PreviewDestinationValidation::Rejected(
            GitHubSkillInstallIssue::DestinationChanged,
        ));
    }
    let Some(root) = resolve_destination(
        &preview.destination,
        project,
        project_root,
        user_root,
        configuration,
    )?
    else {
        return Ok(PreviewDestinationValidation::Rejected(
            GitHubSkillInstallIssue::DestinationChanged,
        ));
    };
    if root != preview.source_root {
        return Ok(PreviewDestinationValidation::Rejected(
            GitHubSkillInstallIssue::DestinationChanged,
        ));
    }
    let target_name = match candidate_target_name(&preview.candidate) {
        Ok(name) => name,
        Err(issue) => return Ok(PreviewDestinationValidation::Rejected(issue)),
    };
    let target_path = root.join(target_name);
    if target_path != preview.target_path {
        return Ok(PreviewDestinationValidation::Rejected(
            GitHubSkillInstallIssue::CandidateChanged,
        ));
    }
    match discovery::install::inspect_install_target(&root, target_name) {
        Ok((identity, true)) if identity == preview.root_identity => {
            Ok(PreviewDestinationValidation::Conflict(target_path))
        }
        Ok((identity, false)) if identity == preview.root_identity => {
            Ok(PreviewDestinationValidation::Ready(root))
        }
        Ok(_) => Ok(PreviewDestinationValidation::Rejected(
            GitHubSkillInstallIssue::DestinationChanged,
        )),
        Err(error) => Ok(PreviewDestinationValidation::Rejected(
            package_install_issue(error),
        )),
    }
}

pub(super) fn candidate_target_name(
    candidate: &GitHubSkillCandidate,
) -> Result<&str, GitHubSkillInstallIssue> {
    candidate
        .skill_path
        .rsplit('/')
        .next()
        .filter(|name| !name.contains('/') && discovery::github::safe_git_path(name))
        .ok_or(GitHubSkillInstallIssue::CandidateChanged)
}

fn validate_install_commit<'a>(
    preview: &GitHubSkillInstallPreview,
    context: &'a InstallContext,
) -> Result<InstallCommitValidation<'a>, RuntimeError> {
    let guard = context
        .lock
        .lock()
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
    let repositories = read_repository_configuration(&context.repository_path)?;
    if !repositories
        .repositories
        .contains(&preview.candidate.repository)
    {
        return Ok(InstallCommitValidation::Rejected(
            GitHubSkillInstallIssue::SourceNotAdded,
        ));
    }
    let configuration: SkillConfiguration = read_configuration(&context.source_path)?;
    match validate_preview_destination(
        preview,
        context.project,
        context.project_root.as_deref(),
        context.user_root.as_deref(),
        &configuration,
    )? {
        PreviewDestinationValidation::Ready(root) => Ok(InstallCommitValidation::Ready {
            root,
            _guard: guard,
        }),
        PreviewDestinationValidation::Conflict(path) => Ok(InstallCommitValidation::Conflict(path)),
        PreviewDestinationValidation::Rejected(issue) => {
            Ok(InstallCommitValidation::Rejected(issue))
        }
    }
}

fn commit_install(request: InstallCommit) -> Result<GitHubSkillInstallOutcome, RuntimeError> {
    let (current_root, _guard) = match validate_install_commit(&request.preview, &request.context)?
    {
        InstallCommitValidation::Rejected(issue) => {
            return Ok(GitHubSkillInstallOutcome::Rejected(issue));
        }
        InstallCommitValidation::Conflict(path) => {
            return Ok(GitHubSkillInstallOutcome::Conflict { path });
        }
        InstallCommitValidation::Ready { root, _guard } => (root, _guard),
    };
    let target_path = request.preview.target_path.clone();
    let candidate = &request.preview.candidate;
    match discovery::install::install_package(
        &current_root,
        candidate,
        request.package,
        request.preview.root_identity,
        discovery::install::InstallTarget::New,
    ) {
        Ok(path) => {
            if let Err(error) = super::update::record_install(
                &request.context.source_path,
                path.clone(),
                (**candidate).clone(),
            ) {
                tracing::warn!(%error, "installed skill but could not record its GitHub source");
            }
            Ok(GitHubSkillInstallOutcome::Installed {
                source_id: request.preview.destination.source_id.clone(),
                path,
                commit_sha: candidate.commit_sha.clone(),
                skill_path: candidate.skill_path.clone(),
            })
        }
        Err(discovery::install::PackageInstallError::Conflict) => {
            Ok(GitHubSkillInstallOutcome::Conflict { path: target_path })
        }
        Err(error) => Ok(GitHubSkillInstallOutcome::Rejected(package_install_issue(
            error,
        ))),
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::skills::discovery::install::PackageFile;
    use std::fs;

    #[tokio::test]
    async fn previewed_bundle_is_published_into_the_registered_skill_library() {
        let scratch = tempfile::tempdir().unwrap();
        let profile = scratch.path().join("profile");
        let _guard = crate::prepare_data_root(&profile).unwrap();
        let runtime = Runtime::open_local(&profile).await.unwrap();
        let skills_root = scratch.path().join("skills");
        fs::create_dir(&skills_root).unwrap();
        let source = runtime
            .register_skill_source(SkillSourceScope::User, &skills_root)
            .await
            .unwrap();
        let repository = GitHubSkillRepositoryId {
            owner: "example".into(),
            repo: "skills".into(),
        };
        assert!(matches!(
            runtime
                .add_github_skill_repository("example/skills".into())
                .await
                .unwrap(),
            GitHubSkillRepositoryAddOutcome::Added(_)
        ));
        let skill_bytes = b"---\nname: release-review\ndescription: Review local files\n---\nRead the release notes.";
        let resource_bytes = b"A synthetic documentation resource.";
        let candidate = GitHubSkillCandidate {
            repository,
            commit_sha: "0".repeat(40),
            tree_sha: "1".repeat(40),
            directory_tree_sha: "2".repeat(40),
            skill_blob_sha: "3".repeat(40),
            skill_path: "collection/release-review".into(),
            name: "release-review".into(),
            description: "Review local files".into(),
            file_count: 2,
            total_bytes: (skill_bytes.len() + resource_bytes.len()) as u64,
        };
        let destination = GitHubSkillDestination {
            scope: SkillSourceScope::User,
            source_id: source.id.clone(),
        };
        let GitHubSkillInstallPreviewOutcome::Ready(preview) = runtime
            .preview_discovered_github_skill_install(candidate.clone(), destination.clone())
            .await
            .unwrap()
        else {
            panic!("the registered Windows skill folder did not yield a preview");
        };
        assert_eq!(fs::read_dir(&skills_root).unwrap().count(), 0);
        // The GitHub verifier supplies these bytes in production. Use a synthetic package here
        // so the fixture needs neither network access nor a remote repository.
        let package = discovery::github::VerifiedSkillPackage {
            files: vec![
                PackageFile {
                    relative_path: "SKILL.md".into(),
                    bytes: skill_bytes.to_vec(),
                    executable: false,
                },
                PackageFile {
                    relative_path: "resources/guide.md".into(),
                    bytes: resource_bytes.to_vec(),
                    executable: false,
                },
            ],
        };
        let context = runtime
            .install_context(SkillSourceScope::User)
            .await
            .unwrap();
        let outcome = commit_install(InstallCommit {
            preview,
            context,
            package,
        })
        .unwrap();
        let GitHubSkillInstallOutcome::Installed {
            source_id, path, ..
        } = outcome
        else {
            panic!("expected a published bundle, got {outcome:?}");
        };
        assert_eq!(source_id, source.id);
        assert_eq!(fs::read(path.join("SKILL.md")).unwrap(), skill_bytes);
        assert_eq!(
            fs::read(path.join("resources/guide.md")).unwrap(),
            resource_bytes
        );
        assert!(
            runtime
                .skill_management_snapshot(None)
                .await
                .unwrap()
                .definitions
                .iter()
                .any(|definition| definition.source_id == source_id
                    && definition.name == "release-review")
        );
        assert!(matches!(
            runtime
                .preview_discovered_github_skill_install(candidate, destination)
                .await
                .unwrap(),
            GitHubSkillInstallPreviewOutcome::Conflict { target_path, .. } if target_path == path
        ));
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}

pub(super) fn package_install_issue(
    error: discovery::install::PackageInstallError,
) -> GitHubSkillInstallIssue {
    match error {
        discovery::install::PackageInstallError::Conflict => {
            GitHubSkillInstallIssue::FilesystemFailure
        }
        discovery::install::PackageInstallError::AtomicNoReplaceUnsupported => {
            GitHubSkillInstallIssue::AtomicNoReplaceUnsupported
        }
        discovery::install::PackageInstallError::UnsafePackage => {
            GitHubSkillInstallIssue::UnsafePackage
        }
        discovery::install::PackageInstallError::DestinationUnavailable => {
            GitHubSkillInstallIssue::DestinationUnavailable
        }
        discovery::install::PackageInstallError::DestinationChanged => {
            GitHubSkillInstallIssue::DestinationChanged
        }
        #[cfg(not(any(unix, windows)))]
        discovery::install::PackageInstallError::UnsupportedPlatform => {
            GitHubSkillInstallIssue::AtomicNoReplaceUnsupported
        }
        discovery::install::PackageInstallError::FilesystemFailure => {
            GitHubSkillInstallIssue::FilesystemFailure
        }
    }
}
