use super::*;
use crate::project_home::ProjectRootRecoveryFeedback;
use std::path::Path;

pub(super) fn project_home_recovery_focus_context_matches(
    shell: &AppShell,
    project: ProjectId,
    selection: ProjectSelection,
    destination_generation: u64,
) -> bool {
    shell.destination == AppDestination::ProjectHome
        && shell.destination_generation == destination_generation
        && shell
            .project_home
            .as_ref()
            .is_some_and(|home| home.project == project && home.selection == selection)
}

pub(super) fn project_home_recovery_should_restore_focus(
    shell: &AppShell,
    project: ProjectId,
    selection: ProjectSelection,
    destination_generation: u64,
    retry_still_owns_focus: bool,
) -> bool {
    retry_still_owns_focus
        && project_home_recovery_focus_context_matches(
            shell,
            project,
            selection,
            destination_generation,
        )
}

impl AppShell {
    pub(super) fn finish_project_root_recovery(
        &mut self,
        outcome: runtime_data::ProjectRootRecoveryOutcome,
        project: ProjectId,
        selection: ProjectSelection,
        destination_generation: u64,
        retry_still_owns_focus: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::FocusHandle> {
        let same_selection = self
            .project_home
            .as_ref()
            .is_some_and(|home| home.project == project && home.selection == selection)
            && self
                .runtime_data
                .as_ref()
                .is_some_and(|data| data.project() == project);
        if !same_selection {
            return None;
        }
        self.project_root_recovery_task.take();

        if let Some(home) = self.project_home.as_mut() {
            home.finish_root_recovery(outcome);
        }
        if outcome == runtime_data::ProjectRootRecoveryOutcome::Recovered {
            let should_restore_focus = project_home_recovery_should_restore_focus(
                self,
                project,
                selection,
                destination_generation,
                retry_still_owns_focus,
            );
            let title_focus = self.project_home_title_focus.clone();
            self.request_project_home_load(cx);
            should_restore_focus.then_some(title_focus)
        } else {
            cx.notify();
            None
        }
    }

    pub(super) fn retry_project_root_recovery(
        &mut self,
        retry_focus: gpui::FocusHandle,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_mut() else {
            return;
        };
        if home.project != data.project() || !home.begin_root_recovery() {
            return;
        }

        let selection = home.selection;
        let project = data.project();
        let destination_generation = self.destination_generation;
        let window_handle = self.window_handle;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.retry_project_root_recovery().await;
            let shell_entity = this.clone();
            let _ = cx.update_window(window_handle, move |_, window, app| {
                let retry_still_owns_focus = retry_focus.is_focused(window);
                let title_focus = shell_entity
                    .update(app, |shell, cx| {
                        shell.finish_project_root_recovery(
                            outcome,
                            project,
                            selection,
                            destination_generation,
                            retry_still_owns_focus,
                            cx,
                        )
                    })
                    .ok()
                    .flatten();
                if let Some(title_focus) = title_focus {
                    title_focus.focus(window, app);
                }
            });
        });
        self.project_root_recovery_task = Some(task);
    }
}

pub(super) fn project_root_recovery_notice(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> Option<AnyElement> {
    match model.root_recovery_issue {
        Some(issue) => project_root_recovery_issue_notice(model, issue, theme, shell),
        None => legacy_rootless_project_notice(model, theme),
    }
}

fn legacy_rootless_project_notice(model: &ProjectHomeModel, theme: &Theme) -> Option<AnyElement> {
    let path = model
        .legacy_rootless_fallback_path
        .as_deref()?
        .display()
        .to_string();
    Some(
        div()
            .id("legacy-rootless-project-notice")
            .role(gpui::Role::Status)
            .w_full()
            .flex()
            .items_start()
            .gap(px(spacing::SM))
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(ICON_SIZE))
                    .text_color(theme.status_waiting),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.status_waiting)
                            .child("Legacy project folder"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Hull is using this project’s original startup folder because no folder is saved:"),
                    )
                    .child(
                        div()
                            .id("legacy-rootless-project-path")
                            .min_w_0()
                            .text_size(px(META_SIZE))
                            .font_family("monospace")
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(path.clone())
                            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)),
                    ),
            )
            .into_any_element(),
    )
}

fn project_root_recovery_issue_notice(
    model: &ProjectHomeModel,
    issue: runtime_data::ProjectRecoveryIssue,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> Option<AnyElement> {
    if issue == runtime_data::ProjectRecoveryIssue::MissingRoot
        && model.root_recovery_path.is_none()
    {
        return Some(project_root_missing_path_notice(theme));
    }
    let path = model.root_recovery_path.as_deref()?.display().to_string();
    let checking = model.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking;
    let (heading, helper) = project_root_recovery_copy(issue)?;
    let result = project_root_recovery_result(model.root_recovery_feedback);
    Some(
        div()
            .id("project-root-recovery-notice")
            .w_full()
            .flex()
            .items_start()
            .gap(px(spacing::SM))
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(ICON_SIZE))
                    .text_color(theme.status_waiting),
            )
            .child(project_root_recovery_details(
                heading, helper, path, result, theme,
            ))
            .child(project_root_recovery_retry_button(checking, theme, shell))
            .into_any_element(),
    )
}

fn project_root_missing_path_notice(theme: &Theme) -> AnyElement {
    div()
        .id("project-root-missing-path-notice")
        .debug_selector(|| "project-root-missing-path-notice".to_owned())
        .role(gpui::Role::Status)
        .w_full()
        .flex()
        .items_start()
        .gap(px(spacing::SM))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(ICON_SIZE))
                .text_color(theme.status_waiting),
        )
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
    issue: runtime_data::ProjectRecoveryIssue,
) -> Option<(&'static str, &'static str)> {
    match issue {
        runtime_data::ProjectRecoveryIssue::MissingRoot => Some((
            "Project folder not found",
            "Put the folder back at this path, then try again.",
        )),
        runtime_data::ProjectRecoveryIssue::RootUnavailable => Some((
            "Project folder unavailable",
            "Make sure the folder is accessible, then try again.",
        )),
        runtime_data::ProjectRecoveryIssue::ContextUnavailable
        | runtime_data::ProjectRecoveryIssue::StartupRecoveryPaused => None,
    }
}

fn project_root_recovery_result(feedback: ProjectRootRecoveryFeedback) -> Option<&'static str> {
    match feedback {
        ProjectRootRecoveryFeedback::Idle | ProjectRootRecoveryFeedback::Checking => None,
        ProjectRootRecoveryFeedback::StillMissing => Some("Still not found."),
        ProjectRootRecoveryFeedback::StillUnavailable => Some("Still unavailable."),
        ProjectRootRecoveryFeedback::CouldNotCheck => {
            Some("Could not check the folder. Try again.")
        }
        ProjectRootRecoveryFeedback::CouldNotFinishRecovery => {
            Some("Couldn't get this project ready. Try again.")
        }
    }
}

fn project_root_recovery_details(
    heading: &'static str,
    helper: &'static str,
    path: String,
    result: Option<&'static str>,
    theme: &Theme,
) -> AnyElement {
    div()
        .id("project-root-recovery-details")
        .role(gpui::Role::Status)
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(heading),
        )
        .child(
            div()
                .id("project-root-recovery-path")
                .min_w_0()
                .text_size(px(META_SIZE))
                .font_family("monospace")
                .truncate()
                .text_color(theme.text_muted)
                .child(project_root_folder_name(&path))
                .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)),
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
    checking: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> AnyElement {
    Button::new("retry-project-root-recovery")
        .debug_selector(|| "retry-project-root-recovery".to_owned())
        .label(if checking { "Checking…" } else { "Try again" })
        .small()
        .secondary()
        .tab_stop(true)
        .disabled(checking)
        .children(checking.then(|| {
            crate::hull_spinner::hull_spinner(crate::theme::HULL_SPINNER_INLINE_SIZE, theme, true)
        }))
        .on_click({
            let weak = shell.clone();
            move |_, window, cx| {
                let Some(retry_focus) = window.focused(cx) else {
                    return;
                };
                let _ = weak.update(cx, |shell, cx| {
                    shell.retry_project_root_recovery(retry_focus, cx);
                });
            }
        })
        .into_any_element()
}

fn project_root_missing_path_helper() -> &'static str {
    "Project files and seat tools are unavailable. Hull can’t add a folder to this project. To use another folder, choose “Add project…” in the project switcher. Hull will add or open it as a separate project, not reconnect this one. You can still review saved project details here."
}

fn project_root_folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_path_keeps_the_project_folder_name_visible() {
        let path = format!("/{}{}", "parent/".repeat(16), "recognizable-project");

        assert!(path.len() >= 120);
        assert_eq!(project_root_folder_name(&path), "recognizable-project");
    }

    #[test]
    fn rootless_project_notice_offers_a_separate_project_route() {
        let copy = project_root_missing_path_helper();

        assert!(copy.contains("seat tools are unavailable"));
        assert!(copy.contains("can’t add a folder to this project"));
        assert!(copy.contains("another folder"));
        assert!(copy.contains("“Add project…” in the project switcher"));
        assert!(copy.contains("separate project"));
        assert!(copy.contains("not reconnect this one"));
        assert!(!copy.contains("+ New project"));
        assert!(copy.contains("review saved project details"));
    }

    #[test]
    fn recovery_failures_name_the_retry_action() {
        assert_eq!(
            project_root_recovery_result(ProjectRootRecoveryFeedback::CouldNotCheck),
            Some("Could not check the folder. Try again.")
        );
        assert_eq!(
            project_root_recovery_result(ProjectRootRecoveryFeedback::CouldNotFinishRecovery),
            Some("Couldn't get this project ready. Try again.")
        );
    }
}
