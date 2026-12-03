use super::super::is_safe_display_character;
pub(super) use super::super::safe_path_text;
use super::*;
use gpui::{AppContext, Context, Entity, WeakEntity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::skills::discovery::{
    GitHubSkillCandidate, GitHubSkillDestination, GitHubSkillInstallIssue,
    GitHubSkillInstallOutcome, GitHubSkillInstallPreview, GitHubSkillInstallPreviewOutcome,
    GitHubSkillRepositories, GitHubSkillRepository, GitHubSkillRepositoryAddOutcome,
    GitHubSkillRepositoryId, GitHubSkillRepositoryRemoveOutcome, GitHubSkillScan,
};
use hull_runtime::{SkillManagementSnapshot, SkillSourceScope, SkillSourceView};
use std::path::PathBuf;

pub(super) fn safe_text(text: &str) -> String {
    text.chars()
        .filter(|character| is_safe_display_character(*character))
        .take(512)
        .collect()
}

struct CandidateInstall {
    candidate: GitHubSkillCandidate,
    destination: SkillSourceView,
    state: CandidateInstallState,
}

enum CandidateInstallState {
    Previewing,
    Ready {
        preview: GitHubSkillInstallPreview,
        target_path: PathBuf,
    },
    Conflict(PathBuf),
    PreviewRejected(GitHubSkillInstallIssue),
    InstallRejected(GitHubSkillInstallIssue),
    Installing(PathBuf),
    Installed(PathBuf),
    Failed(String),
}

#[cfg(test)]
mod tests;

#[cfg(feature = "offscreen-capture")]
mod capture;
mod install;
mod render;
mod scan_feedback;
mod source;

use scan_feedback::scan_source;

pub(super) struct DiscoverSkillsView {
    data: Option<RuntimeHostData>,
    project: Option<ProjectId>,
    parent: WeakEntity<SkillsView>,
    repositories: Option<GitHubSkillRepositories>,
    scans: Vec<GitHubSkillScan>,
    destinations: Vec<SkillSourceView>,
    install: Option<CandidateInstall>,
    install_context: tokio_util::sync::CancellationToken,
    filter: Entity<InputState>,
    repository_input: Entity<InputState>,
    error: Option<String>,
    pub(super) read_error: Option<std::rc::Rc<()>>,
    pub(super) dismissed_read_error: Option<std::rc::Rc<()>>,
    pub(super) loading: bool,
    busy: bool,
    task: Option<gpui::Task<()>>,
}

impl DiscoverSkillsView {
    pub(super) fn new(
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        parent: WeakEntity<SkillsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search these repositories"));
        let repository_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo or GitHub URL"));
        cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&repository_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut view = Self {
            data,
            project,
            parent,
            repositories: None,
            scans: Vec::new(),
            destinations: Vec::new(),
            install: None,
            install_context: tokio_util::sync::CancellationToken::new(),
            filter,
            repository_input,
            error: None,
            read_error: None,
            dismissed_read_error: None,
            loading: false,
            busy: false,
            task: None,
        };
        view.refresh(cx);
        view
    }

    pub(super) fn set_context(
        &mut self,
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        let install_in_flight = self.install_in_flight();
        if !install_in_flight {
            self.task.take();
            self.busy = false;
        }
        let host_changed = match (&self.data, &data) {
            (Some(old), Some(new)) => !old.same_host(new),
            (None, None) => false,
            _ => true,
        };
        if self.project != project || host_changed {
            self.install_context.cancel();
            self.install_context = tokio_util::sync::CancellationToken::new();
            self.repositories = None;
            self.scans.clear();
            self.destinations.clear();
            self.error = None;
            self.read_error = None;
            if !install_in_flight {
                self.install = None;
            }
        }
        self.data = data;
        self.project = project;
        if self.data.is_none() {
            self.error = None;
            self.read_error = None;
            self.repositories = None;
            self.scans.clear();
            self.destinations.clear();
            if !install_in_flight {
                self.install = None;
            }
            self.loading = false;
        } else {
            self.refresh(cx);
        }
        self.sync_read_toast(cx);
        cx.notify();
    }

    fn sync_read_toast(&self, cx: &mut Context<Self>) {
        let parent = self.parent.clone();
        cx.defer(move |cx| {
            parent
                .update(cx, |view, cx| view.sync_discover_read_toast(cx))
                .ok();
        });
    }

    pub(super) fn is_current_read_error(&self, identity: &std::rc::Rc<()>) -> bool {
        self.read_error
            .as_ref()
            .is_some_and(|current| std::rc::Rc::ptr_eq(current, identity))
    }

    fn install_in_flight(&self) -> bool {
        self.install
            .as_ref()
            .is_some_and(|install| matches!(install.state, CandidateInstallState::Installing(_)))
    }

    fn back_to_skills(&mut self, cx: &mut Context<Self>) {
        if self.install_in_flight() {
            return;
        }
        let id = cx.entity_id();
        let context = self.install_context.clone();
        self.parent
            .update(cx, |view, cx| {
                if view
                    .discover
                    .as_ref()
                    .is_some_and(|discover| discover.entity_id() == id)
                {
                    context.cancel();
                    view.discover = None;
                    view.sync_discover_read_toast(cx);
                    view.sync_agent_install_toast(cx);
                    cx.notify();
                }
            })
            .ok();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.task.take();
        let Some(data) = self.data.clone() else {
            self.repositories = None;
            self.loading = false;
            self.scans.clear();
            return;
        };
        self.loading = true;
        self.read_error = None;
        self.sync_read_toast(cx);
        #[cfg(feature = "offscreen-capture")]
        if capture::source(&data, cx).is_some() {
            capture::refresh(self, data, cx);
            return;
        }
        let project = self.project;
        let task = cx.spawn(async move |this, cx| {
            let repositories = data
                .submit_project_command(|runtime| async move {
                    runtime.github_skill_repositories().await
                })
                .await;
            let destinations = data
                .submit_project_command(move |runtime| async move {
                    runtime.skill_management_snapshot(project).await
                })
                .await;
            let repositories_succeeded = repositories.is_ok();
            let destinations_succeeded = destinations.is_ok();
            this.update(cx, |view, cx| {
                view.loading = false;
                view.task = None;
                match repositories {
                    Ok(repositories) => {
                        let registered = repositories
                            .sources
                            .iter()
                            .map(|source| source.id.clone())
                            .collect::<Vec<_>>();
                        view.scans
                            .retain(|scan| registered.contains(&scan.repository.id));
                        view.repositories = Some(repositories);
                    }
                    Err(_) => {}
                }
                if let Ok(snapshot) = destinations {
                    view.set_destinations(snapshot);
                }
                if !repositories_succeeded || !destinations_succeeded {
                    view.read_error = Some(std::rc::Rc::new(()));
                }
                view.sync_read_toast(cx);
                if view.repositories.is_some()
                    && view.destinations.is_empty()
                    && !view.install_in_flight()
                {
                    view.install = None;
                }
                cx.notify();
            })
            .ok();
        });
        self.task = Some(task);
    }

    fn add_and_scan(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.repositories.is_none() {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        self.error = None;
        let scan = scan_source(&data, cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.add_github_skill_repository(input).await
                })
                .await;
            let (repository, scan_result, error) = match result {
                Ok(GitHubSkillRepositoryAddOutcome::Added(repository))
                | Ok(GitHubSkillRepositoryAddOutcome::AlreadyAdded(repository)) => {
                    let id = repository.id.clone();
                    let scan = scan.run(&data, id).await;
                    (Some(repository), Some(scan), None)
                }
                Ok(GitHubSkillRepositoryAddOutcome::InvalidInput) => (
                    None,
                    None,
                    Some("Enter a public GitHub repository as owner/repo or URL.".to_owned()),
                ),
                Err(error) => (None, None, Some(error.to_string())),
            };
            this.update_in(cx, |view, window, cx| {
                view.busy = false;
                view.task = None;
                if let Some(repository) = repository {
                    view.upsert_repository(repository);
                }
                if let Some(scan_result) = scan_result {
                    match scan_result {
                        Ok(scan) => view.apply_scan(scan, window, cx),
                        Err(error) => view.error = Some(error.to_string()),
                    }
                }
                if let Some(error) = error {
                    view.error = Some(error);
                }
                cx.notify();
            })
            .ok();
        });
        self.task = Some(task);
        cx.notify();
    }

    fn remove_repository(&mut self, repository: GitHubSkillRepositoryId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        self.error = None;
        let task = cx.spawn(async move |this, cx| {
            let remove_id = repository.clone();
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.remove_github_skill_repository(remove_id).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                view.task = None;
                match result {
                    Ok(GitHubSkillRepositoryRemoveOutcome::Removed)
                    | Ok(GitHubSkillRepositoryRemoveOutcome::NotAdded) => {
                        if let Some(repositories) = &mut view.repositories {
                            repositories
                                .sources
                                .retain(|source| source.id != repository);
                        }
                        view.scans.retain(|scan| scan.repository.id != repository);
                        view.error = None;
                        view.refresh(cx);
                    }
                    Ok(GitHubSkillRepositoryRemoveOutcome::InvalidId) => {
                        view.error = Some("That repository registration is invalid.".to_owned());
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        self.task = Some(task);
        cx.notify();
    }

    fn scan_repository(
        &mut self,
        repository: GitHubSkillRepositoryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy
            || !self.repositories.as_ref().is_some_and(|repositories| {
                repositories
                    .sources
                    .iter()
                    .any(|source| source.id == repository)
            })
        {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        self.error = None;
        let scan = scan_source(&data, cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = scan.run(&data, repository).await;
            this.update_in(cx, |view, window, cx| {
                view.busy = false;
                view.task = None;
                match result {
                    Ok(scan) => view.apply_scan(scan, window, cx),
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        self.task = Some(task);
        cx.notify();
    }

    fn upsert_repository(&mut self, repository: GitHubSkillRepository) {
        let Some(repositories) = self.repositories.as_mut() else {
            return;
        };
        if !repositories
            .sources
            .iter()
            .any(|source| source.id == repository.id)
        {
            repositories.sources.push(repository);
            repositories
                .sources
                .sort_by_key(|source| (source.id.owner.clone(), source.id.repo.clone()));
        }
    }

    fn upsert_scan(&mut self, scan: GitHubSkillScan) {
        self.scans
            .retain(|existing| existing.repository.id != scan.repository.id);
        self.scans.push(scan);
        self.scans.sort_by_key(|scan| {
            (
                scan.repository.id.owner.clone(),
                scan.repository.id.repo.clone(),
            )
        });
    }

    fn set_destinations(&mut self, snapshot: SkillManagementSnapshot) {
        self.destinations = snapshot
            .sources
            .into_iter()
            .filter(|source| source.path.is_some())
            .filter(|source| match source.scope {
                Some(SkillSourceScope::User) => true,
                Some(SkillSourceScope::Project(project)) => self.project == Some(project),
                None => false,
            })
            .collect();
        self.destinations.sort_by_key(|source| match source.scope {
            Some(SkillSourceScope::Project(_)) => 0,
            Some(SkillSourceScope::User) => 1,
            None => 2,
        });
    }

    fn preview_install(
        &mut self,
        candidate: GitHubSkillCandidate,
        destination: SkillSourceView,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let (Some(data), Some(scope)) = (self.data.clone(), destination.scope) else {
            return;
        };
        if !self
            .destinations
            .iter()
            .any(|source| source.id == destination.id)
        {
            return;
        }
        #[cfg(feature = "offscreen-capture")]
        if capture::source(&data, cx).is_some()
            && candidate.repository.owner.as_str() == "capture"
            && candidate.repository.repo.as_str() == "skills"
            && candidate.skill_path == "available"
            && let Some(path) = destination.path.as_ref()
        {
            self.install = Some(CandidateInstall {
                state: CandidateInstallState::Conflict(path.join("available")),
                candidate,
                destination,
            });
            cx.notify();
            return;
        }
        let request_candidate = candidate.clone();
        let request_destination = GitHubSkillDestination {
            scope,
            source_id: destination.id.clone(),
        };
        self.busy = true;
        self.install = Some(CandidateInstall {
            candidate,
            destination,
            state: CandidateInstallState::Previewing,
        });
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .preview_discovered_github_skill_install(
                            request_candidate,
                            request_destination,
                        )
                        .await
                })
                .await;
            this.update(cx, |view, cx| view.complete_preview(result, cx))
                .ok();
        });
        self.task = Some(task);
        cx.notify();
    }

    fn complete_preview<E>(
        &mut self,
        result: Result<GitHubSkillInstallPreviewOutcome, E>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.task = None;
        match result {
            Ok(GitHubSkillInstallPreviewOutcome::Ready(preview)) => {
                let target_path = preview.target_path().to_path_buf();
                self.set_install_state(CandidateInstallState::Ready {
                    preview,
                    target_path,
                });
            }
            Ok(GitHubSkillInstallPreviewOutcome::Conflict { target_path, .. }) => {
                self.set_install_state(CandidateInstallState::Conflict(target_path));
            }
            Ok(GitHubSkillInstallPreviewOutcome::Rejected(issue)) => {
                self.set_install_state(CandidateInstallState::PreviewRejected(issue));
            }
            Err(_error) => self.set_install_state(CandidateInstallState::Failed(
                "Could not check the destination. Retry the preview before adding.".to_owned(),
            )),
        }
        cx.notify();
    }

    fn set_install_state(&mut self, state: CandidateInstallState) {
        if let Some(install) = &mut self.install {
            install.state = state;
        }
    }

    fn activate_install(
        &mut self,
        candidate: GitHubSkillCandidate,
        destination: SkillSourceView,
        cx: &mut Context<Self>,
    ) {
        let Some(install) = self.install.as_mut().filter(|install| {
            install.candidate == candidate && install.destination.id == destination.id
        }) else {
            self.preview_install(candidate, destination, cx);
            return;
        };
        let CandidateInstallState::Ready {
            preview,
            target_path,
        } = std::mem::replace(&mut install.state, CandidateInstallState::Previewing)
        else {
            self.preview_install(candidate, destination, cx);
            return;
        };
        let target_path = target_path.clone();
        let Some(data) = self.data.clone() else {
            self.set_install_state(CandidateInstallState::Failed(
                "Hull is not connected to a Runtime.".to_owned(),
            ));
            return;
        };
        self.busy = true;
        self.set_install_state(CandidateInstallState::Installing(target_path.clone()));
        let context = self.install_context.clone();
        let task = cx.spawn(async move |this, cx| {
            let outcome = data
                .submit_project_command(move |runtime| async move {
                    runtime.install_discovered_github_skill(preview).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                if context.is_cancelled() {
                    view.install = None;
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(GitHubSkillInstallOutcome::Installed { path, .. }) => {
                        view.set_install_state(CandidateInstallState::Installed(path));
                        view.parent.update(cx, |parent, cx| parent.refresh(cx)).ok();
                    }
                    Ok(GitHubSkillInstallOutcome::Conflict { path }) => {
                        view.set_install_state(CandidateInstallState::Conflict(path));
                    }
                    Ok(GitHubSkillInstallOutcome::Rejected(issue)) => {
                        view.set_install_state(CandidateInstallState::InstallRejected(issue));
                    }
                    Err(_error) => view.set_install_state(CandidateInstallState::Failed(
                        "Hull could not confirm whether the addition finished. Verify the destination before taking further action.".to_owned(),
                    )),
                }
                cx.notify();
            })
            .ok();
        });
        task.detach();
        cx.notify();
    }

    fn add_suggestion(
        &mut self,
        repository: &GitHubSkillRepositoryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_and_scan(
            format!("{}/{}", repository.owner, repository.repo),
            window,
            cx,
        );
    }

    fn filtered_candidates(&self, query: &str) -> Vec<GitHubSkillCandidate> {
        let query = query.to_lowercase();
        self.scans
            .iter()
            .flat_map(|scan| scan.candidates.iter())
            .filter(|candidate| {
                query.is_empty()
                    || candidate.name.to_lowercase().contains(&query)
                    || candidate.description.to_lowercase().contains(&query)
                    || candidate.repository.owner.to_lowercase().contains(&query)
                    || candidate.repository.repo.to_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    }
}
