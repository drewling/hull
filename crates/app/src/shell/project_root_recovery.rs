use super::*;
use crate::runtime_data::ProjectRootRecoveryOutcome;
use crate::theme::ActiveHullTheme as _;
use std::path::Path;

impl AppShell {
    pub(super) fn finish_project_root_recovery(
        &mut self,
        outcome: crate::runtime_data::ProjectRootRecoveryOutcome,
        project: ProjectId,
        selection: ProjectSelection,
        retry_still_owns_focus: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::FocusHandle> {
        self.project_root_recovery_task.take();
        let home = self.project_home.as_mut().filter(|home| {
            home.project == project
                && home.root_recovery_checking
                && self
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == project)
        })?;
        // Reselecting the same project carries its running check, but not the old focus intent.
        let same_selection = home.selection == selection;
        home.finish_root_recovery(outcome);
        self.sync_project_home_rows(cx);
        if matches!(
            outcome,
            crate::runtime_data::ProjectRootRecoveryOutcome::Recovered
        ) {
            let should_restore_focus = same_selection
                && retry_still_owns_focus
                && self.destination == AppDestination::ProjectHome;
            let title_focus = self.project_home_view.read(cx).title_focus.clone();
            self.request_project_home_load(cx);
            should_restore_focus.then_some(title_focus)
        } else {
            cx.notify();
            None
        }
    }

    /// Asks for the project's new folder; cancelling leaves the project as it was.
    pub(super) fn locate_project_folder(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_ref() else {
            return;
        };
        if home.project != data.project()
            || !home.shows_missing_folder_recovery()
            || home.root_recovery_checking
            || self.project_root_recovery_task.is_some()
        {
            return;
        }
        let (project, selection) = (home.project, home.selection);
        let window_handle = self.window_handle;
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Locate".into()),
        });
        let task = cx.spawn(async move |this, cx| {
            let folder = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "folder picker failed");
                    None
                }
                Err(_) => None,
            };
            let Some(folder) = folder else {
                // The view may already be closed.
                this.update(cx, |shell, _| shell.project_root_recovery_task = None)
                    .ok();
                return;
            };
            let started = this
                .update(cx, |shell, cx| {
                    let started = shell.project_home.as_mut().is_some_and(|home| {
                        home.project == project
                            && home.selection == selection
                            && home.begin_root_recovery()
                    });
                    cx.notify();
                    started
                })
                .unwrap_or(false);
            if !started {
                return;
            }
            let outcome = data.locate_project_root(folder).await;
            // The view or window may already be closed.
            cx.update_window(window_handle, move |_, _, app| {
                this.update(app, |shell, cx| {
                    shell.finish_project_root_recovery(outcome, project, selection, false, cx);
                })
                .ok();
            })
            .ok();
        });
        self.project_root_recovery_task = Some(task);
    }

    fn retry_project_root_recovery(
        &mut self,
        selection: ProjectSelection,
        issue: crate::runtime_data::ProjectRecoveryIssue,
        retry_focus: gpui::FocusHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_mut() else {
            return;
        };
        if self.destination != AppDestination::ProjectHome
            || home.project != data.project()
            || home.selection != selection
            || home.root_recovery_issue != Some(issue)
            || home.root_recovery_path.is_none()
            || !home.begin_root_recovery()
        {
            return;
        }

        let project = data.project();
        let window_handle = self.window_handle;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.retry_project_root_recovery().await;
            let shell_entity = this.clone();
            // The view or window may already be closed.
            cx.update_window(window_handle, move |_, window, app| {
                let retry_still_owns_focus = retry_focus.is_focused(window);
                let title_focus = shell_entity
                    .update(app, |shell, cx| {
                        shell.finish_project_root_recovery(
                            outcome,
                            project,
                            selection,
                            retry_still_owns_focus,
                            cx,
                        )
                    })
                    .ok()
                    .flatten();
                if let Some(title_focus) = title_focus {
                    title_focus.focus(window, app);
                }
            })
            .ok();
        });
        self.project_root_recovery_task = Some(task);
    }
}

pub(super) fn project_root_recovery_notice(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    model
        .root_recovery_issue
        .and_then(|issue| project_root_recovery_issue_notice(model, issue, shell, cx))
}

fn project_root_recovery_issue_notice(
    model: &ProjectHomeModel,
    issue: crate::runtime_data::ProjectRecoveryIssue,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    let theme = cx.hull_theme();
    let card = crate::components::raised_surface(theme)
        .flex()
        .w_full()
        .items_start()
        .gap(px(spacing::SM))
        .mt(px(spacing::LG))
        .px(px(spacing::MD))
        .py(px(spacing::SM));
    if issue == crate::runtime_data::ProjectRecoveryIssue::MissingRoot
        && model.root_recovery_path.is_none()
    {
        return Some(project_root_missing_path_notice(
            card.child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(ICON_SIZE))
                    .text_color(theme.status_waiting),
            ),
            cx,
        ));
    }
    let path = model.root_recovery_path.as_deref()?;
    let checking = model.root_recovery_checking;
    let copy = project_root_recovery_copy(issue, model.shows_missing_folder_recovery())?;
    let locate = model.shows_missing_folder_recovery();
    let result = project_root_recovery_result(model.root_recovery_result);
    Some(
        card.id("project-root-recovery-notice")
            .child(project_root_recovery_details(copy, path, result, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(project_root_recovery_retry_button(
                        (model.selection, issue),
                        checking,
                        if locate {
                            crate::components::ActionVariant::Default
                        } else {
                            crate::components::ActionVariant::Primary
                        },
                        shell,
                        cx,
                    ))
                    .when(locate, |row| {
                        row.child(project_root_locate_button(checking, shell))
                    }),
            )
            .into_any_element(),
    )
}

fn project_root_missing_path_notice(notice: gpui::Div, cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
    notice
        .id("project-root-missing-path-notice")
        .debug_selector(|| "project-root-missing-path-notice".to_owned())
        .role(gpui::Role::Status)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .id("project-root-missing-path-heading")
                        .text_size(px(BODY_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Project folder not saved"),
                )
                .child(
                    div()
                        .id("project-root-missing-path-helper")
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(project_root_missing_path_helper()),
                ),
        )
        .into_any_element()
}

fn project_root_recovery_copy(
    issue: crate::runtime_data::ProjectRecoveryIssue,
    can_locate: bool,
) -> Option<(&'static str, &'static str)> {
    match issue {
        crate::runtime_data::ProjectRecoveryIssue::MissingRoot => Some((
            "Project folder not found",
            if can_locate {
                "If you moved or renamed it, locate it. Otherwise put it back and retry."
            } else {
                "Put the folder back at this path, then try again."
            },
        )),
        crate::runtime_data::ProjectRecoveryIssue::RootUnavailable => Some((
            "Project folder unavailable",
            "Make sure the folder is accessible, then retry.",
        )),
        crate::runtime_data::ProjectRecoveryIssue::ContextUnavailable => None,
    }
}

fn project_root_recovery_result(
    result: Option<ProjectRootRecoveryOutcome>,
) -> Option<&'static str> {
    Some(match result? {
        ProjectRootRecoveryOutcome::Recovered => return None,
        ProjectRootRecoveryOutcome::StillMissing => "Still not found.",
        ProjectRootRecoveryOutcome::StillUnavailable => "Still unavailable.",
        ProjectRootRecoveryOutcome::CouldNotCheck => "Could not check the folder. Try again.",
        ProjectRootRecoveryOutcome::FolderRejected => {
            "That folder can’t be used for this project. Choose another."
        }
        ProjectRootRecoveryOutcome::FolderInUse => {
            "Another project already uses that folder. Choose another."
        }
        ProjectRootRecoveryOutcome::CouldNotFinishRecovery => {
            "Couldn't get this project ready. Try again."
        }
    })
}

fn project_root_recovery_details(
    (heading, helper): (&'static str, &'static str),
    path: &Path,
    result: Option<&'static str>,
    cx: &gpui::App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let tooltip_path = path.display().to_string();
    div()
        .id("project-root-recovery-details")
        .role(gpui::Role::Status)
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.status_error)
                .child(heading),
        )
        .child(
            div()
                .id("project-root-recovery-path")
                .min_w_0()
                .text_size(px(META_SIZE))
                .truncate()
                .text_color(theme.text_muted)
                .child(project_root_folder_name(path))
                .tooltip(move |window, cx| Tooltip::new(tooltip_path.clone()).build(window, cx)),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(helper),
        )
        .when_some(result, |this, result| {
            this.child(
                div()
                    .id("project-root-recovery-result")
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(result),
            )
        })
        .into_any_element()
}

fn project_root_recovery_retry_button(
    (selection, issue): (ProjectSelection, crate::runtime_data::ProjectRecoveryIssue),
    checking: bool,
    variant: crate::components::ActionVariant,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> AnyElement {
    crate::components::action_button(
        "retry-project-root-recovery",
        variant,
        crate::components::ActionSize::Default,
    )
    .debug_selector(|| "retry-project-root-recovery".to_owned())
    .label(if checking { "Checking…" } else { "Retry" })
    .when(
        matches!(variant, crate::components::ActionVariant::Primary),
        |button| button.w(px(crate::theme::WIDE_RETRY_WIDTH)),
    )
    .when(checking, |button| {
        button
            .role(gpui::Role::Status)
            .accessibility_label("Checking…")
    })
    .tab_stop(true)
    .disabled(checking)
    .children(checking.then(|| {
        crate::hull_spinner::hull_spinner(crate::hull_spinner::HULL_SPINNER_INLINE_SIZE, true, cx)
    }))
    .on_click({
        let weak = shell.clone();
        move |_, window, cx| {
            let Some(retry_focus) = window.focused(cx) else {
                return;
            };
            // The view or window may already be closed.
            weak.update(cx, |shell, cx| {
                shell.retry_project_root_recovery(selection, issue, retry_focus, cx);
            })
            .ok();
        }
    })
    .into_any_element()
}

fn project_root_locate_button(checking: bool, shell: &gpui::WeakEntity<AppShell>) -> AnyElement {
    crate::components::action_button(
        "locate-project-folder",
        crate::components::ActionVariant::Primary,
        crate::components::ActionSize::Default,
    )
    .debug_selector(|| "locate-project-folder".to_owned())
    .label("Locate Folder…")
    .tab_stop(true)
    .disabled(checking)
    .on_click({
        let weak = shell.clone();
        move |_, _, cx| {
            // The view or window may already be closed.
            weak.update(cx, |shell, cx| shell.locate_project_folder(cx))
                .ok();
        }
    })
    .into_any_element()
}

fn project_root_missing_path_helper() -> &'static str {
    "Project files and seat tools are unavailable. Hull can’t add a folder to this project. To use another folder, choose “Add project…” in the project switcher. Hull will add or open it as a separate project, not reconnect this one. You can still review saved project details here."
}

pub(super) fn project_root_folder_name(path: &Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
