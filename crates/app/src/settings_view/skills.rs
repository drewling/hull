use crate::runtime_data::RuntimeHostData;
use gpui::{AppContext, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_core::ProjectId;
use hull_runtime::skills::discovery::{
    GitHubSkillInstallIssue, GitHubSkillUpdate, GitHubSkillUpdateCheck, GitHubSkillUpdateOutcome,
};
use hull_runtime::skills::{SkillDefinitionIdentity, SkillSourceId};
use hull_runtime::{
    SkillDefinitionStatus, SkillManagementSnapshot, SkillSourceScope, SkillSourceView,
};
use std::{cell::Cell, collections::HashMap, fmt::Display, rc::Rc};

struct SkillToggleToast;

struct SkillToggleFailure {
    target: (SkillDefinitionIdentity, Option<hull_core::ContentHash>),
    enabled: bool,
}

#[derive(Clone)]
struct SkillDetail {
    identity: SkillDefinitionIdentity,
    revision: Option<hull_core::ContentHash>,
    name: String,
    description: String,
    body: String,
    can_delete: bool,
    mode: SkillDetailMode,
}

/// The latest GitHub update check or update for one installed skill.
#[derive(Clone)]
enum SkillUpdateState {
    Checking,
    UpToDate,
    Available {
        update: Rc<GitHubSkillUpdate>,
        show_changes: bool,
    },
    Updating(Rc<GitHubSkillUpdate>),
    Failed {
        title: &'static str,
        reason: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkillDetailMode {
    Summary,
    Expanded,
    ConfirmDelete,
}

pub(super) struct SkillsView {
    data: Option<RuntimeHostData>,
    project: Option<ProjectId>,
    window_handle: gpui::AnyWindowHandle,
    active: bool,
    filter: Entity<InputState>,
    pub(super) scroll: gpui::ScrollHandle,
    row_focus: HashMap<SkillDefinitionIdentity, (gpui::FocusHandle, Rc<Cell<bool>>)>,
    folders_focus: gpui::FocusHandle,
    folders_was_focused: Rc<Cell<bool>>,
    folder_scroll: gpui::ScrollHandle,
    folder_add_focus: (gpui::FocusHandle, Rc<Cell<bool>>),
    folder_retry_focus: (gpui::FocusHandle, Rc<Cell<bool>>),
    folder_source_focus: HashMap<SkillSourceId, (gpui::FocusHandle, Rc<Cell<bool>>)>,
    install_focus: gpui::FocusHandle,
    install_was_focused: Rc<Cell<bool>>,
    snapshot: Option<SkillManagementSnapshot>,
    error: Option<String>,
    busy: bool,
    loading: bool,
    refresh_task: Option<gpui::Task<()>>,
    definition_task: Option<gpui::Task<()>>,
    delete_task: Option<gpui::Task<()>>,
    unregister_task: Option<gpui::Task<()>>,
    register_task: Option<(SkillSourceScope, gpui::Task<()>)>,
    library_context: tokio_util::sync::CancellationToken,
    toggle_task: Option<gpui::Task<()>>,
    detail: Option<SkillDetail>,
    updates: HashMap<SkillDefinitionIdentity, SkillUpdateState>,
    update_tasks: HashMap<SkillDefinitionIdentity, gpui::Task<()>>,
    toggle_retry: Option<Rc<SkillToggleFailure>>,
    discover: Option<Entity<discover::DiscoverSkillsView>>,
    agent_install_enabled: Option<bool>,
    agent_install_error: Option<Rc<str>>,
    agent_install_retry: Option<bool>,
    agent_install_busy: bool,
    agent_install_read_task: Option<gpui::Task<()>>,
    agent_install_write_task: Option<gpui::Task<()>>,
}

impl SkillsView {
    pub(super) fn new(
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search skills"));
        cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut view = Self {
            data,
            project,
            window_handle: window.window_handle(),
            active: false,
            filter,
            scroll: gpui::ScrollHandle::new(),
            row_focus: HashMap::new(),
            folders_focus: cx.focus_handle(),
            folders_was_focused: Rc::default(),
            folder_scroll: gpui::ScrollHandle::new(),
            folder_add_focus: (cx.focus_handle(), Rc::default()),
            folder_retry_focus: (cx.focus_handle(), Rc::default()),
            folder_source_focus: HashMap::new(),
            install_focus: cx.focus_handle(),
            install_was_focused: Rc::default(),
            snapshot: None,
            error: None,
            busy: false,
            loading: false,
            refresh_task: None,
            definition_task: None,
            delete_task: None,
            unregister_task: None,
            register_task: None,
            library_context: tokio_util::sync::CancellationToken::new(),
            toggle_task: None,
            detail: None,
            updates: HashMap::new(),
            update_tasks: HashMap::new(),
            toggle_retry: None,
            discover: None,
            agent_install_enabled: None,
            agent_install_error: None,
            agent_install_retry: None,
            agent_install_busy: false,
            agent_install_read_task: None,
            agent_install_write_task: None,
        };
        view.refresh_agent_install_setting(cx);
        view.refresh(cx);
        view
    }

    pub(super) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.sync_agent_install_toast(cx);
            self.sync_discover_read_toast(cx);
        }
    }

    pub(super) fn set_context(
        &mut self,
        data: Option<RuntimeHostData>,
        project: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        let project_changed = self.project != project;
        let disconnected = data.is_none();
        let same_host = self
            .data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if !same_host {
            if self.toggle_task.take().is_some() {
                self.busy = false;
            }
            if self.toggle_retry.take().is_some() {
                let window = self.window_handle;
                let view = cx.weak_entity();
                cx.defer(move |cx| {
                    if view
                        .read_with(cx, |view, _| view.toggle_retry.is_none())
                        .is_ok_and(|current| current)
                    {
                        drop(window.update(cx, |_, window, cx| {
                            use crate::toast_stack::ToastWindowExt as _;
                            window.remove_toast::<SkillToggleToast>(cx);
                        }));
                    }
                });
            }
            self.agent_install_read_task.take();
            self.agent_install_write_task.take();
            self.agent_install_enabled = None;
            self.agent_install_error = None;
            self.agent_install_retry = None;
            self.agent_install_busy = false;
            self.sync_agent_install_toast(cx);
        }
        self.data = data.clone();
        if project_changed {
            self.project = project;
        }
        if project_changed || !same_host {
            self.clear_library_reads(!same_host);
        }
        if project_changed || disconnected {
            self.toggle_retry = None;
        }
        if let Some(discover) = &self.discover {
            discover.update(cx, |view, cx| view.set_context(data, project, cx));
        }
        self.refresh_agent_install_setting(cx);
        self.refresh(cx);
        cx.notify();
    }

    pub(super) fn set_project(&mut self, project: Option<ProjectId>, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            self.clear_library_reads(false);
            self.toggle_retry = None;
            if let Some(discover) = &self.discover {
                discover.update(cx, |view, cx| {
                    view.set_context(self.data.clone(), project, cx)
                });
            }
            self.refresh(cx);
            cx.notify();
        }
    }

    fn clear_library_reads(&mut self, host_changed: bool) {
        self.library_context.cancel();
        self.library_context = tokio_util::sync::CancellationToken::new();
        let reading = self.definition_task.take().is_some();
        let deleting = self.delete_task.take().is_some();
        let unregistering = self.unregister_task.take().is_some();
        let register_stale = self.register_task.as_ref().is_some_and(|(scope, _)| {
            host_changed || matches!(scope, SkillSourceScope::Project(project) if self.project != Some(*project))
        });
        if register_stale {
            self.register_task.take();
        }
        if reading || deleting || unregistering || register_stale {
            self.busy = false;
        }
        self.snapshot = None;
        self.error = None;
        self.detail = None;
        self.updates.clear();
        self.update_tasks.clear();
    }

    fn open_discover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.discover.is_none() {
            let data = self.data.clone();
            let project = self.project;
            let parent = cx.weak_entity();
            self.discover =
                Some(cx.new(|cx| {
                    discover::DiscoverSkillsView::new(data, project, parent, window, cx)
                }));
            self.sync_agent_install_toast(cx);
        }
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_task.take();
        let Some(data) = self.data.clone() else {
            self.snapshot = None;
            self.loading = false;
            return;
        };
        self.loading = true;
        let project = self.project;
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.skill_management_snapshot(project).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.loading = false;
                view.refresh_task = None;
                match result {
                    Ok(snapshot) => {
                        let mut previous = std::mem::take(&mut view.row_focus);
                        view.row_focus = snapshot
                            .definitions
                            .iter()
                            .map(|item| {
                                let focus = previous
                                    .remove(&item.identity)
                                    .unwrap_or_else(|| (cx.focus_handle(), Rc::default()));
                                (item.identity.clone(), focus)
                            })
                            .collect();
                        let mut previous = std::mem::take(&mut view.folder_source_focus);
                        view.folder_source_focus = snapshot
                            .sources
                            .iter()
                            .filter(|source| source.can_unregister)
                            .map(|source| {
                                let focus = previous
                                    .remove(&source.id)
                                    .unwrap_or_else(|| (cx.focus_handle(), Rc::default()));
                                (source.id.clone(), focus)
                            })
                            .collect();
                        view.snapshot = Some(snapshot);
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        self.refresh_task = Some(task);
    }

    fn sync_agent_install_toast(&self, cx: &mut Context<Self>) {
        let window = self.window_handle;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| view.show_agent_install_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_agent_install_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("skill-install-setting", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        if !self.active || self.discover.is_some() {
            return;
        }
        let Some(failure) = self.agent_install_error.clone() else {
            return;
        };
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message(failure.to_string()),
            cx,
        );
    }

    fn retry_agent_install_setting(
        &mut self,
        failure: &Rc<str>,
        host: &Option<RuntimeHostData>,
        retry_value: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if !self.active
            || self.discover.is_some()
            || self.agent_install_busy
            || self.agent_install_read_task.is_some()
            || self.agent_install_retry != retry_value
            || !self
                .agent_install_error
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, failure))
            || !self
                .data
                .as_ref()
                .zip(host.as_ref())
                .is_some_and(|(current, rendered)| current.same_host(rendered))
        {
            return;
        }
        if let Some(enabled) = retry_value {
            self.set_agent_install_enabled(enabled, cx);
        } else {
            self.refresh_agent_install_setting(cx);
        }
    }

    fn refresh_agent_install_setting(&mut self, cx: &mut Context<Self>) {
        self.agent_install_read_task.take();
        let Some(data) = self.data.clone() else {
            self.agent_install_enabled = None;
            self.agent_install_error = None;
            return;
        };
        if self.agent_install_busy {
            return;
        }
        self.agent_install_enabled = None;
        self.agent_install_error = None;
        self.sync_agent_install_toast(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(|runtime| async move {
                    runtime.github_skill_agent_install_enabled().await
                })
                .await;
            this.update(cx, |view, cx| {
                view.agent_install_read_task = None;
                match result {
                    Ok(enabled) => {
                        view.agent_install_enabled = Some(enabled);
                        view.agent_install_error = None;
                    }
                    Err(_) => {
                        view.agent_install_enabled = None;
                        view.agent_install_retry = None;
                        view.agent_install_error = Some("Couldn’t load the setting.".into());
                    }
                }
                view.sync_agent_install_toast(cx);
                cx.notify();
            })
            .ok();
        });
        self.agent_install_read_task = Some(task);
    }

    fn set_agent_install_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.agent_install_busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.agent_install_read_task.take();
        self.agent_install_busy = true;
        self.agent_install_error = None;
        self.sync_agent_install_toast(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .set_github_skill_agent_install_enabled(enabled)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.agent_install_write_task = None;
                view.agent_install_busy = false;
                match result {
                    Ok(()) => {
                        view.agent_install_enabled = Some(enabled);
                        view.agent_install_retry = None;
                        view.agent_install_error = None;
                    }
                    Err(_) => {
                        view.agent_install_retry = Some(enabled);
                        view.agent_install_error = Some("Couldn’t save the setting.".into());
                    }
                }
                view.sync_agent_install_toast(cx);
                cx.notify();
            })
            .ok();
        });
        self.agent_install_write_task = Some(task);
        cx.notify();
    }

    fn set_enabled(
        &mut self,
        (identity, revision): (SkillDefinitionIdentity, Option<hull_core::ContentHash>),
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        use crate::toast_stack::ToastWindowExt as _;
        window.remove_toast::<SkillToggleToast>(cx);
        self.toggle_retry = None;
        self.busy = true;
        let project = self.project;
        let window_handle = window.window_handle();
        let retry = (identity.clone(), revision.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .set_skill_definition_enabled(project, identity, revision, enabled)
                        .await
                })
                .await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |view, cx| {
                    view.toggle_task = None;
                    view.busy = false;
                    if view.project != project {
                        cx.notify();
                        return;
                    }
                    if result.is_err() {
                        let failure = Rc::new(SkillToggleFailure {
                            target: retry,
                            enabled,
                        });
                        view.toggle_retry = Some(failure.clone());
                        view.show_toggle_error(failure, window, cx);
                    }
                    view.refresh(cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        });
        self.toggle_task = Some(task);
    }

    fn show_toggle_error(
        &self,
        failure: Rc<SkillToggleFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        let weak = cx.weak_entity();
        let project = self.project;
        let host = self.data.clone();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<SkillToggleToast>()
                .message("Couldn’t save the skill setting.")
                .action(move |_, _| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    let host = host.clone();
                    crate::theme::toast_retry("retry-skill-enabled").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                if view.project == project
                                    && view.data.as_ref().zip(host.as_ref()).is_some_and(
                                        |(current, rendered)| current.same_host(rendered),
                                    )
                                    && view
                                        .toggle_retry
                                        .as_ref()
                                        .is_some_and(|current| Rc::ptr_eq(current, &failure))
                                {
                                    view.set_enabled(
                                        failure.target.clone(),
                                        failure.enabled,
                                        window,
                                        cx,
                                    );
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    fn read_definition(&mut self, mut detail: SkillDetail, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        let project = self.project;
        let identity = detail.identity.clone();
        let revision = detail.revision.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .read_skill_definition(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.definition_task = None;
                view.busy = false;
                match result {
                    Ok(skill) => {
                        detail.revision = skill.metadata.definition_hash;
                        detail.body = skill.body;
                        detail.mode = SkillDetailMode::Summary;
                        view.detail = Some(detail);
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        self.definition_task = Some(task);
    }

    /// Checks GitHub once for a newer revision of an installed skill.
    fn check_for_update(&mut self, identity: SkillDefinitionIdentity, cx: &mut Context<Self>) {
        if self.update_tasks.contains_key(&identity) {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.updates
            .insert(identity.clone(), SkillUpdateState::Checking);
        let key = identity.clone();
        let target = identity.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.check_github_skill_update(target).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.update_tasks.remove(&identity);
                let state = match result {
                    Ok(GitHubSkillUpdateCheck::UpToDate) => SkillUpdateState::UpToDate,
                    Ok(GitHubSkillUpdateCheck::Available(update)) => SkillUpdateState::Available {
                        update: Rc::new(*update),
                        show_changes: false,
                    },
                    Ok(GitHubSkillUpdateCheck::Failed(issue)) => SkillUpdateState::Failed {
                        title: "Couldn’t check for updates",
                        reason: update_issue_message(issue).to_owned(),
                    },
                    Err(error) => SkillUpdateState::Failed {
                        title: "Couldn’t check for updates",
                        reason: error.to_string(),
                    },
                };
                view.updates.insert(identity, state);
                cx.notify();
            })
            .ok();
        });
        self.update_tasks.insert(key, task);
        cx.notify();
    }

    /// Installs the checked revision; Runtime refuses when the installed files were edited.
    fn update_skill(&mut self, identity: SkillDefinitionIdentity, cx: &mut Context<Self>) {
        let Some(SkillUpdateState::Available { update, .. }) = self.updates.get(&identity) else {
            return;
        };
        let update = update.clone();
        if !update.local_edits.is_empty() || self.update_tasks.contains_key(&identity) {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.updates
            .insert(identity.clone(), SkillUpdateState::Updating(update.clone()));
        let key = identity.clone();
        let target = identity.clone();
        let request = (*update).clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.update_github_skill(target, request).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.update_tasks.remove(&identity);
                let state = match result {
                    Ok(GitHubSkillUpdateOutcome::Updated { revision }) => {
                        if let Some(detail) = view
                            .detail
                            .clone()
                            .filter(|detail| detail.identity == identity)
                        {
                            view.read_definition(
                                SkillDetail {
                                    revision: Some(revision),
                                    ..detail
                                },
                                cx,
                            );
                        }
                        view.refresh(cx);
                        SkillUpdateState::UpToDate
                    }
                    Ok(GitHubSkillUpdateOutcome::LocalChanges(local_edits)) => {
                        let mut update = (*update).clone();
                        update.local_edits = local_edits;
                        SkillUpdateState::Available {
                            update: Rc::new(update),
                            show_changes: false,
                        }
                    }
                    Ok(GitHubSkillUpdateOutcome::Rejected(issue)) => SkillUpdateState::Failed {
                        title: "Couldn’t update",
                        reason: update_issue_message(issue).to_owned(),
                    },
                    Err(error) => SkillUpdateState::Failed {
                        title: "Couldn’t update",
                        reason: error.to_string(),
                    },
                };
                view.updates.insert(identity, state);
                cx.notify();
            })
            .ok();
        });
        self.update_tasks.insert(key, task);
        cx.notify();
    }

    fn reveal_definition(
        &mut self,
        identity: SkillDefinitionIdentity,
        revision: Option<hull_core::ContentHash>,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let project = self.project;
        let reveal_context = self.library_context.clone();
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .skill_definition_reveal_path(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                if reveal_context.is_cancelled() {
                    return;
                }
                match result {
                    Ok(path) => cx.reveal_path(&path),
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_definition(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        if self.busy || !detail.can_delete {
            return;
        }
        if detail.mode != SkillDetailMode::ConfirmDelete {
            if let Some(detail) = &mut self.detail {
                detail.mode = SkillDetailMode::ConfirmDelete;
            }
            cx.notify();
            return;
        }
        let identity = detail.identity.clone();
        let revision = detail.revision.clone();
        let project = self.project;
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .delete_skill_definition(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.delete_task = None;
                view.busy = false;
                match result {
                    Ok(()) => {
                        view.detail = None;
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                if let Some(detail) = &mut view.detail {
                    detail.mode = SkillDetailMode::Summary;
                }
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        });
        self.delete_task = Some(task);
    }

    fn register_folder(&mut self, scope: SkillSourceScope, cx: &mut Context<Self>) {
        if self.busy
            || matches!(scope, SkillSourceScope::Project(project) if self.project != Some(project))
        {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add skills folder".into()),
        });
        let weak = cx.entity().downgrade();
        let host = data.clone();
        self.busy = true;
        let task = cx.spawn(async move |_, cx| {
            let current = |view: &SkillsView| {
                view.data.as_ref().is_some_and(|data| data.same_host(&host))
                    && !matches!(scope, SkillSourceScope::Project(project) if view.project != Some(project))
            };
            let selected = folder_picker_path(response.await);
            let path = weak.update(cx, |view, cx| {
                if current(view) {
                    match selected {
                        Ok(Some(path)) => return Some(path),
                        Ok(None) => {}
                        Err(error) => view.error = Some(error),
                    }
                }
                view.register_task = None;
                view.busy = false;
                cx.notify();
                None
            }).ok().flatten();
            let Some(path) = path else {
                return;
            };
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.register_skill_source(scope, &path).await
                })
                .await;
            weak.update(cx, |view, cx| {
                view.register_task = None;
                view.busy = false;
                if current(view) {
                    view.error = result.err().map(|error| error.to_string());
                    view.refresh(cx);
                } else {
                    cx.notify();
                }
            }).ok();
        });
        self.register_task = Some((scope, task));
        cx.notify();
    }

    fn unregister_folder(&mut self, source: SkillSourceView, cx: &mut Context<Self>) {
        let source_is_current = self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.sources.iter().any(|registered| {
                registered.id == source.id
                    && registered.scope == source.scope
                    && registered.can_unregister
            })
        });
        let scope_is_current = match source.scope {
            Some(SkillSourceScope::User) => true,
            Some(SkillSourceScope::Project(project)) => self.project == Some(project),
            None => false,
        };
        if self.busy || !source.can_unregister || !source_is_current || !scope_is_current {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.unregister_skill_source(source.id).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.unregister_task = None;
                view.busy = false;
                view.error = result.err().map(|error| error.to_string());
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        });
        self.unregister_task = Some(task);
    }
}

fn update_issue_message(issue: GitHubSkillInstallIssue) -> &'static str {
    match issue {
        GitHubSkillInstallIssue::CandidateChanged => {
            "The skill changed on GitHub while Hull was checking, or it was moved or removed."
        }
        GitHubSkillInstallIssue::RequestTimedOut => "GitHub didn’t respond.",
        issue => discover::install_issue_message(issue),
    }
}

fn folder_picker_path<T, E, F>(
    result: Result<Result<Option<Vec<T>>, E>, F>,
) -> Result<Option<T>, String>
where
    E: Display,
    F: Display,
{
    match result {
        Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
        Ok(Err(error)) => Err(format!("Could not open folder picker: {error}")),
        Err(_) => Err("Folder picker stopped before returning a selection.".to_owned()),
    }
}

mod detail;
mod discover;
mod folders;
mod render;
#[cfg(test)]
mod tests;
