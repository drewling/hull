use crate::runtime_data::RuntimeHostData;
use gpui::{AppContext, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_core::ProjectId;
use hull_runtime::skills::SkillDefinitionIdentity;
use hull_runtime::{
    SkillDefinitionStatus, SkillManagementSnapshot, SkillSourceScope, SkillSourceView,
};
use std::fmt::Display;

struct SkillDetail {
    identity: SkillDefinitionIdentity,
    revision: Option<hull_core::ContentHash>,
    name: String,
    description: String,
    body: String,
    status: SkillDefinitionStatus,
    can_delete: bool,
}

pub(super) struct SkillsView {
    data: Option<RuntimeHostData>,
    project: Option<ProjectId>,
    filter: Entity<InputState>,
    snapshot: Option<SkillManagementSnapshot>,
    error: Option<String>,
    busy: bool,
    loading: bool,
    refresh_task: Option<gpui::Task<()>>,
    detail: Option<SkillDetail>,
    definition_expanded: bool,
    confirm_delete: bool,
    discover: Option<Entity<discover::DiscoverSkillsView>>,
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
            filter,
            snapshot: None,
            error: None,
            busy: false,
            loading: false,
            refresh_task: None,
            detail: None,
            definition_expanded: false,
            confirm_delete: false,
            discover: None,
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
        let project_changed = self.project != project;
        let disconnected = data.is_none();
        self.data = data.clone();
        if project_changed {
            self.project = project;
        }
        if project_changed || disconnected {
            self.snapshot = None;
            self.error = None;
            self.detail = None;
            self.confirm_delete = false;
            self.definition_expanded = false;
        }
        if let Some(discover) = &self.discover {
            discover.update(cx, |view, cx| view.set_context(data, project, cx));
        }
        self.refresh(cx);
        cx.notify();
    }

    pub(super) fn set_project(&mut self, project: Option<ProjectId>, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            self.snapshot = None;
            self.error = None;
            self.detail = None;
            self.confirm_delete = false;
            self.definition_expanded = false;
            if let Some(discover) = &self.discover {
                discover.update(cx, |view, cx| {
                    view.set_context(self.data.clone(), project, cx)
                });
            }
            self.refresh(cx);
            cx.notify();
        }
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
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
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

    fn set_enabled(
        &mut self,
        identity: SkillDefinitionIdentity,
        revision: Option<hull_core::ContentHash>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        let project = self.project;
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .set_skill_definition_enabled(project, identity, revision, enabled)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                view.error = result.err().map(|error| error.to_string());
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn read_definition(
        &mut self,
        identity: SkillDefinitionIdentity,
        revision: Option<hull_core::ContentHash>,
        name: String,
        description: String,
        status: SkillDefinitionStatus,
        can_delete: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.busy = true;
        let project = self.project;
        let detail_identity = identity.clone();
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .read_skill_definition(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(skill) => {
                        view.detail = Some(SkillDetail {
                            identity: detail_identity,
                            revision: skill.metadata.definition_hash,
                            name,
                            description,
                            body: skill.body,
                            status,
                            can_delete,
                        });
                        view.definition_expanded = false;
                        view.confirm_delete = false;
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .skill_definition_reveal_path(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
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
        if !self.confirm_delete {
            self.confirm_delete = true;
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
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .delete_skill_definition(project, identity, revision)
                        .await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(()) => {
                        view.detail = None;
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                view.confirm_delete = false;
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn register_folder(&mut self, scope: SkillSourceScope, cx: &mut Context<Self>) {
        if self.busy || matches!(scope, SkillSourceScope::Project(_) if self.project.is_none()) {
            return;
        }
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add skills folder".into()),
        });
        let Some(data) = self.data.clone() else {
            return;
        };
        let weak = cx.entity().downgrade();
        self.busy = true;
        cx.spawn(async move |_, cx| {
            let selected = match folder_picker_path(response.await) {
                Ok(path) => path,
                Err(error) => {
                    weak.update(cx, |view, cx| {
                        view.busy = false;
                        view.error = Some(error);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            if let Some(path) = selected {
                let result = data
                    .submit_project_command(move |runtime| async move {
                        runtime.register_skill_source(scope, &path).await
                    })
                    .await;
                weak.update(cx, |view, cx| {
                    view.busy = false;
                    view.error = result.err().map(|error| error.to_string());
                    view.refresh(cx);
                })
                .ok();
            } else {
                weak.update(cx, |view, cx| {
                    view.busy = false;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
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
        cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.unregister_skill_source(source.id).await
                })
                .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                view.error = result.err().map(|error| error.to_string());
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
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

mod discover;
mod folders;
mod render;
#[cfg(test)]
mod tests;
