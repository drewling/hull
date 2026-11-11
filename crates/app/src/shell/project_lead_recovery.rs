use super::*;
use crate::project_home::{ProjectHomeSection, ProjectLeadRestoreState};
use crate::theme::ActiveHullTheme as _;
use hull_runtime::ProjectLeadState;

pub(super) fn project_lead_recovery(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    let theme = cx.hull_theme();
    match &model.lead_designation {
        ProjectHomeSection::Ready(designation)
            if designation.state == ProjectLeadState::Revoked => {}
        ProjectHomeSection::Failed(_) => {
            let weak = shell.clone();
            let retry = Button::new("retry-project-lead-status")
                .label("Retry")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, AppShell::request_project_home_load).ok();
                })
                .into_any_element();
            return Some(recovery_card(
                "Default lead status unavailable",
                "Hull couldn’t confirm whether this project’s default lead is active.",
                Some(retry),
                cx,
            ));
        }
        ProjectHomeSection::Ready(_) | ProjectHomeSection::Loading => return None,
    }

    let restoring = model.lead_restore == ProjectLeadRestoreState::Restoring;
    let body = if let ProjectLeadRestoreState::Failed(message) = &model.lead_restore {
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child("This project’s default lead was removed. Restore it to manage the team. Existing seats and work will be kept.")
            .child(
                div()
                    .text_color(theme.status_error)
                    .child(message.clone()),
            )
    } else {
        div().child("This project’s default lead was removed. Restore it to manage the team. Existing seats and work will be kept.")
    };

    let weak = shell.clone();
    let restore = Button::new("restore-default-project-lead")
        .label(if restoring {
            "Restoring default lead…"
        } else {
            "Restore default lead"
        })
        .small()
        .primary()
        .disabled(restoring)
        .on_click(move |_, _, cx| {
            // The view or window may already be closed.
            weak.update(cx, AppShell::restore_default_project_lead).ok();
        })
        .into_any_element();

    Some(recovery_card(
        "Default lead unavailable",
        body,
        Some(restore),
        cx,
    ))
}

fn recovery_card(
    title: &'static str,
    body: impl IntoElement,
    action: Option<AnyElement>,
    cx: &gpui::App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        );
    if let Some(action) = action {
        content = content.child(action);
    }
    div()
        .w_full()
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .p(px(spacing::MD))
        .child(content)
        .into_any_element()
}

impl AppShell {
    pub(super) fn restore_default_project_lead(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let Some(home) = self.project_home.as_mut() else {
            return;
        };
        if home.project != data.project()
            || home.lead_restore == ProjectLeadRestoreState::Restoring
            || !matches!(
                &home.lead_designation,
                ProjectHomeSection::Ready(designation)
                    if designation.state == ProjectLeadState::Revoked
            )
        {
            return;
        }

        let selection = home.selection;
        home.lead_restore = ProjectLeadRestoreState::Restoring;
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = data.restore_default_project_lead().await;
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                let still_selected = shell.project_home.as_ref().is_some_and(|home| {
                    home.selection == selection && home.project == data.project()
                });
                if !still_selected {
                    return;
                }
                if let Ok(provision) = result {
                    let cursor = shell.project_event_progress.applied_cursor();
                    shell.request_project_home_load(cx);
                    if let Some(home) = shell.project_home.as_mut() {
                        home.record_restored_lead(provision.designation, cursor);
                    }
                    cx.notify();
                } else {
                    if let Some(home) = shell.project_home.as_mut() {
                        home.lead_restore = ProjectLeadRestoreState::Failed(
                            "Couldn’t restore the default lead. Try again.".to_owned(),
                        );
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        self.project_home_task = Some(task);
    }
}
