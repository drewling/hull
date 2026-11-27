use super::*;
use crate::project_home::ProjectRootRecoveryFeedback;
use crate::theme::ActiveHullTheme as _;
use gpui_component::{Colorize, Sizable, button::ButtonCustomVariant};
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
        if matches!(
            outcome,
            crate::runtime_data::ProjectRootRecoveryOutcome::Recovered
        ) {
            let should_restore_focus =
                retry_still_owns_focus && self.destination == AppDestination::ProjectHome;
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
    if issue == crate::runtime_data::ProjectRecoveryIssue::MissingRoot
        && model.root_recovery_path.is_none()
    {
        return Some(project_root_missing_path_notice(cx));
    }
    let path = model.root_recovery_path.as_deref()?.display().to_string();
    let checking = model.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking;
    let copy = project_root_recovery_copy(issue)?;
    let result = project_root_recovery_result(model.root_recovery_feedback);
    let unavailable = model.shows_unavailable_folder_recovery();
    Some(
        div()
            .id("project-root-recovery-notice")
            .w_full()
            .flex()
            .items_start()
            .gap(px(spacing::SM))
            .when(unavailable, |notice| {
                notice
                    .mt(px(spacing::LG))
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
            })
            .when(!unavailable, |notice| {
                notice.child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(ICON_SIZE))
                        .text_color(theme.status_waiting),
                )
            })
            .child(project_root_recovery_details(
                copy,
                path,
                result,
                unavailable,
                cx,
            ))
            .child(project_root_recovery_retry_button(
                checking,
                unavailable,
                shell,
                cx,
            ))
            .into_any_element(),
    )
}

fn project_root_missing_path_notice(cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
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
    issue: crate::runtime_data::ProjectRecoveryIssue,
) -> Option<(&'static str, &'static str)> {
    match issue {
        crate::runtime_data::ProjectRecoveryIssue::MissingRoot => Some((
            "Project folder not found",
            "Put the folder back at this path, then try again.",
        )),
        crate::runtime_data::ProjectRecoveryIssue::RootUnavailable => Some((
            "Project folder unavailable",
            "Make sure the folder is accessible, then retry.",
        )),
        crate::runtime_data::ProjectRecoveryIssue::ContextUnavailable => None,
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
    (heading, helper): (&'static str, &'static str),
    path: String,
    result: Option<&'static str>,
    unavailable: bool,
    cx: &gpui::App,
) -> AnyElement {
    let theme = cx.hull_theme();
    div()
        .id("project-root-recovery-details")
        .role(gpui::Role::Status)
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .when(unavailable, |details| {
            details.line_height(px(crate::theme::PROJECT_FOLDER_RECOVERY_LINE_HEIGHT))
        })
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if unavailable {
                    theme.status_error
                } else {
                    theme.text
                })
                .child(heading),
        )
        .child(
            div()
                .id("project-root-recovery-path")
                .min_w_0()
                .text_size(px(META_SIZE))
                .when(!unavailable, |path| path.font_family("monospace"))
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
    unavailable: bool,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> AnyElement {
    Button::new("retry-project-root-recovery")
        .debug_selector(|| "retry-project-root-recovery".to_owned())
        .label(match (checking, unavailable) {
            (true, _) => "Checking…",
            (false, true) => "Retry",
            (false, false) => "Try again",
        })
        .small()
        .when(unavailable, |button| {
            let theme = cx.hull_theme();
            let accent: gpui::Hsla = theme.accent.into();
            button
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(accent)
                        .foreground(theme.on_accent.into())
                        .hover(accent.mix_oklab(theme.text.into(), 0.08))
                        .active(accent.mix_oklab(theme.text.into(), 0.16)),
                )
                // The custom variant's resting fill is blended with transparency.
                .when(!checking, |button| button.bg(theme.accent))
                .w(px(crate::theme::PROJECT_FOLDER_RETRY_WIDTH))
                .h(px(CONTROL_HEIGHT))
                .rounded(px(CONTROL_HEIGHT / 2.0))
        })
        .when(!unavailable, |button| button.secondary())
        .tab_stop(true)
        .disabled(checking)
        .children(checking.then(|| {
            crate::hull_spinner::hull_spinner(
                crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                true,
                cx,
            )
        }))
        .on_click({
            let weak = shell.clone();
            move |_, window, cx| {
                let Some(retry_focus) = window.focused(cx) else {
                    return;
                };
                // The view or window may already be closed.
                weak.update(cx, |shell, cx| {
                    shell.retry_project_root_recovery(retry_focus, cx);
                })
                .ok();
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
    fn missing_folder_notice_offers_a_separate_project_route() {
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
