use super::*;
use crate::project_home::ProjectRootRecoveryFeedback;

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
    if model.root_recovery_issue.is_none() {
        let path = model
            .legacy_rootless_fallback_path
            .as_deref()?
            .display()
            .to_string();
        return Some(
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
                                .tooltip(move |window, cx| {
                                    Tooltip::new(path.clone()).build(window, cx)
                                }),
                        ),
                )
                .into_any_element(),
        );
    }

    let issue = model.root_recovery_issue?;
    let path = model.root_recovery_path.as_deref()?.display().to_string();
    let checking = model.root_recovery_feedback == ProjectRootRecoveryFeedback::Checking;
    let (heading, helper) = match issue {
        runtime_data::ProjectRecoveryIssue::MissingRoot => (
            "Project folder not found",
            "Put the folder back at this path, then try again.",
        ),
        runtime_data::ProjectRecoveryIssue::RootUnavailable => (
            "Project folder unavailable",
            "Make sure the folder is accessible, then try again.",
        ),
        runtime_data::ProjectRecoveryIssue::ContextUnavailable
        | runtime_data::ProjectRecoveryIssue::StartupRecoveryPaused => return None,
    };
    let result = match model.root_recovery_feedback {
        ProjectRootRecoveryFeedback::Idle | ProjectRootRecoveryFeedback::Checking => None,
        ProjectRootRecoveryFeedback::StillMissing => Some("Still not found."),
        ProjectRootRecoveryFeedback::StillUnavailable => Some("Still unavailable."),
        ProjectRootRecoveryFeedback::CouldNotCheck => Some("Could not check the folder."),
        ProjectRootRecoveryFeedback::CouldNotFinishRecovery => Some("Could not finish recovery."),
    };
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
                            .child(path.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(path.clone()).build(window, cx)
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
                                .role(gpui::Role::Status)
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(result),
                        )
                    }),
            )
            .child(
                Button::new("retry-project-root-recovery")
                    .debug_selector(|| "retry-project-root-recovery".to_owned())
                    .label(if checking { "Checking…" } else { "Try again" })
                    .small()
                    .ghost()
                    .tab_stop(true)
                    .loading(checking)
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
                    }),
            )
            .into_any_element(),
    )
}
