use super::*;
use hull_runtime::skills::discovery::{GitHubSkillScanIssue, GitHubSkillScanStatus};
use std::path::Path;

pub(super) const REPOSITORY: &str = "capture/skills";
pub(super) const DELAY: std::time::Duration = std::time::Duration::from_secs(3);

pub(super) fn source(data: &RuntimeHostData, cx: &gpui::App) -> Option<PathBuf> {
    cx.try_global::<crate::offscreen_capture::CaptureScenario>()?;
    let data_dir = data.data_dir()?;
    let root = data_dir.join("capture-skill-repository");
    (data_dir.join(".hull-capture-scratch").is_file() && root.is_dir()).then_some(root)
}

pub(super) fn refresh(
    view: &mut DiscoverSkillsView,
    data: RuntimeHostData,
    cx: &mut Context<DiscoverSkillsView>,
) {
    let executor = cx.background_executor().clone();
    let project = view.project;
    view.destinations.clear();
    view.task = Some(cx.spawn(async move |this, cx| {
        executor.timer(DELAY).await;
        let repositories = data
            .submit_project_command(|runtime| async move {
                runtime
                    .add_github_skill_repository(REPOSITORY.to_owned())
                    .await?;
                let repositories = runtime.github_skill_repositories().await?;
                let destinations = runtime.skill_management_snapshot(project).await?;
                Ok((repositories, destinations))
            })
            .await;
        this.update(cx, |view, cx| {
            view.loading = false;
            view.task = None;
            match repositories {
                Ok((repositories, destinations)) => {
                    view.repositories = Some(repositories);
                    view.set_destinations(destinations);
                }
                Err(error) => view.error = Some(error.to_string()),
            }
            cx.notify();
        })
        .ok();
    }));
}

pub(super) fn scan(root: &Path, id: GitHubSkillRepositoryId) -> GitHubSkillScan {
    let mut candidates = Vec::new();
    let mut status = GitHubSkillScanStatus::Complete;
    for name in ["available", "broken"] {
        let Ok(bytes) = std::fs::read(root.join(name).join("SKILL.md")) else {
            status = GitHubSkillScanStatus::Incomplete(GitHubSkillScanIssue::InvalidResponse);
            continue;
        };
        if (id.owner.as_str(), id.repo.as_str()) != ("capture", "skills") {
            status = GitHubSkillScanStatus::Incomplete(GitHubSkillScanIssue::SourceNotAdded);
            break;
        }
        candidates.push(GitHubSkillCandidate {
            repository: id.clone(),
            // Capture candidates cannot enter install preview; these are not remote identities.
            commit_sha: String::new(),
            tree_sha: String::new(),
            directory_tree_sha: String::new(),
            skill_path: name.to_owned(),
            skill_blob_sha: String::new(),
            name: name.to_owned(),
            description: "Synthetic local skill for capture".to_owned(),
            file_count: 1,
            total_bytes: bytes.len() as u64,
        });
    }
    GitHubSkillScan {
        repository: GitHubSkillRepository {
            canonical_url: format!("https://github.com/{}/{}", id.owner, id.repo),
            id,
        },
        status,
        candidates,
    }
}
