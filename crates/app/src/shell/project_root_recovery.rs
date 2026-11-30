use super::*;
use crate::project_home::ProjectRootRecoveryFeedback;
use crate::theme::ActiveHullTheme as _;
use gpui_component::tooltip::ManagedTooltipExt as _;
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
                && home.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking
                && self
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == project)
        })?;
        // Reselecting the same project carries its running check, but not the old focus intent.
        let same_selection = home.selection == selection;
        home.finish_root_recovery(outcome);
        if matches!(
            outcome,
            crate::runtime_data::ProjectRootRecoveryOutcome::Recovered
        ) {
            let should_restore_focus = same_selection
                && retry_still_owns_focus
                && self.destination == AppDestination::ProjectHome;
            let title_focus = self.project_home_title_focus.clone();
            self.request_project_home_load(cx);
            should_restore_focus.then_some(title_focus)
        } else {
            cx.notify();
            None
        }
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
    let missing_path = issue == crate::runtime_data::ProjectRecoveryIssue::MissingRoot
        && model.root_recovery_path.is_none();
    let unavailable = !missing_path && model.shows_unavailable_folder_recovery();
    let notice = if unavailable {
        crate::components::raised_surface(theme)
    } else {
        div()
    }
    .flex()
    .flex_row()
    .w_full()
    .items_start()
    .gap(px(spacing::SM))
    .when(!unavailable, |notice| {
        notice.child(
            Icon::new(IconName::TriangleAlert)
                .size(px(ICON_SIZE))
                .text_color(theme.status_waiting),
        )
    });
    if missing_path {
        return Some(project_root_missing_path_notice(notice, cx));
    }
    let path = model.root_recovery_path.as_deref()?;
    let checking = model.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking;
    let copy = project_root_recovery_copy(issue)?;
    let result = project_root_recovery_result(model.root_recovery_feedback);
    Some(
        notice
            .id("project-root-recovery-notice")
            .when(unavailable, |notice| {
                notice
                    .mt(px(spacing::LG))
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
            })
            .child(project_root_recovery_details(
                copy,
                path,
                result,
                unavailable,
                cx,
            ))
            .child(project_root_recovery_retry_button(
                (model.selection, issue),
                checking,
                unavailable,
                shell,
                cx,
            ))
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
    path: &Path,
    result: Option<&'static str>,
    unavailable: bool,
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
        .when(unavailable, |details| {
            details.line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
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
                .child(project_root_folder_name(path))
                .managed_tooltip(move |window, cx| {
                    Tooltip::new(tooltip_path.clone()).build(window, cx)
                }),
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
    unavailable: bool,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> AnyElement {
    crate::components::action_button(
        "retry-project-root-recovery",
        if unavailable {
            crate::components::ActionVariant::Primary
        } else {
            crate::components::ActionVariant::Secondary
        },
        if unavailable {
            crate::components::ActionSize::Default
        } else {
            crate::components::ActionSize::Small
        },
    )
    .debug_selector(|| "retry-project-root-recovery".to_owned())
    .label(if checking {
        "Checking…"
    } else if unavailable {
        "Retry"
    } else {
        "Try again"
    })
    .when(unavailable, |button| {
        button.w(px(crate::theme::WIDE_RETRY_WIDTH))
    })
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

fn project_root_missing_path_helper() -> &'static str {
    "Project files and seat tools are unavailable. Hull can’t add a folder to this project. To use another folder, choose “Add project…” in the project switcher. Hull will add or open it as a separate project, not reconnect this one. You can still review saved project details here."
}

pub(super) fn project_root_folder_name(path: &Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_path_keeps_the_project_folder_name_visible() {
        let path = format!("/{}{}", "parent/".repeat(16), "recognizable-project");

        assert!(path.len() >= 120);
        assert_eq!(
            project_root_folder_name(Path::new(&path)),
            "recognizable-project"
        );
    }

    #[cfg(unix)]
    #[test]
    fn project_folder_name_uses_lossy_basename_and_keeps_path_fallback() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let path = Path::new(OsStr::from_bytes(b"/parent/project-\xff"));
        assert_eq!(project_root_folder_name(path), "project-�");
        for path in [Path::new("/"), Path::new("")] {
            assert_eq!(project_root_folder_name(path), path.display().to_string());
        }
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
