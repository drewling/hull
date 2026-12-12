use super::ProjectLoadError::{Runtime, TaskFailed};
use super::project_home_rendering::{
    project_cost_label_for, project_seat_state_counts, seat_state_summary,
};
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;

pub(super) fn project_home_metadata(
    model: Option<&ProjectHomeModel>,
    root_recovery_visible: bool,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let mut properties = h_flex()
        .gap(px(spacing::MD))
        .flex_wrap()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted);
    let mut live_status_note: Option<String> = None;
    if let Some(model) = model {
        match &model.metadata {
            ProjectHomeSection::Ready(project) => match model.project_root() {
                Some(root) => {
                    let folder_name = super::project_root_recovery::project_root_folder_name(root);
                    let tooltip_path = root.display().to_string();
                    properties = properties.child(
                        h_flex()
                            .id("project-home-path")
                            .gap(px(spacing::XXS))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tooltip_path.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Folder).size(px(ICON_SIZE)))
                            .child(
                                div()
                                    .text_color(if model.root_recovery_issue.is_some() {
                                        theme.status_waiting
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(folder_name),
                            ),
                    );
                    for (index, folder) in project.added_folders.iter().enumerate() {
                        let tooltip_path = folder.root.display().to_string();
                        properties = properties.child(
                            h_flex()
                                .id(("project-home-added-folder", index))
                                .gap(px(spacing::XXS))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tooltip_path.clone()).build(window, cx)
                                })
                                .child(Icon::new(IconName::Folder).size(px(ICON_SIZE)))
                                .child(folder.name.clone()),
                        );
                    }
                }
                None => properties = properties.child("Folder not set"),
            },
            ProjectHomeSection::Loading => properties = properties.child("Loading folder"),
            ProjectHomeSection::Failed(error) => {
                let message = match error {
                    ProjectLoadError::Busy => "Project data is busy",
                    ProjectLoadError::ExecutorStopped => "Project data service stopped",
                    Runtime(_) | TaskFailed(_) => "Couldn't load project data",
                };
                let selection = model.selection;
                let read = model.metadata_read;
                let weak = shell.clone();
                properties = properties
                    .child(message)
                    .when(!root_recovery_visible, |properties| {
                        properties.child(
                            action_button(
                                "retry-project-home-metadata",
                                ActionVariant::Quiet,
                                ActionSize::Small,
                            )
                            .label("Retry")
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |shell, cx| {
                                    shell.retry_project_metadata(selection, read, cx)
                                })
                                .ok();
                            }),
                        )
                    });
            }
        }
        match &model.seats {
            ProjectHomeSection::Ready(seats) => {
                let seat_count = seats.len();
                let seat_suffix = if seat_count == 1 { "" } else { "s" };
                let mut seat_summary = h_flex()
                    .gap(px(spacing::XXS))
                    .child(format!("{seat_count} seat{seat_suffix}"));
                if let Some((working, waiting, idle, unknown)) =
                    project_seat_state_counts(model, seats)
                {
                    if working + waiting + idle + unknown > 0 {
                        seat_summary = seat_summary
                            .child("·")
                            .child(seat_state_summary(working, waiting, idle, unknown, cx));
                    }
                } else {
                    live_status_note = Some("Live status is unconfirmed.".to_owned());
                }
                properties = properties.child(seat_summary);
            }
            ProjectHomeSection::Loading => properties = properties.child("Loading seats"),
            ProjectHomeSection::Failed(_) => {
                let selection = model.selection;
                let read = model.seats_read;
                let weak = shell.clone();
                properties = properties.child("Seat count unavailable").when(
                    !root_recovery_visible,
                    |properties| {
                        properties.child(
                            action_button(
                                "retry-project-home-seats",
                                ActionVariant::Quiet,
                                ActionSize::Small,
                            )
                            .label("Retry")
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |shell, cx| {
                                    shell.retry_project_seats(selection, read, cx)
                                })
                                .ok();
                            }),
                        )
                    },
                );
            }
        }
        let no_active_work = matches!(
            &model.active_work,
            ProjectHomeSection::Ready(snapshot) if snapshot.items.is_empty() && !snapshot.has_more
        );
        properties = properties.child(
            h_flex()
                .gap(px(spacing::XXXS))
                .child(Icon::new(IconName::ChartPie).size(px(ICON_SIZE)))
                .child(project_cost_label_for(model.cost, no_active_work)),
        );
    }
    let notice = if root_recovery_visible {
        None
    } else {
        model.and_then(|model| {
            model
                .recovery_issue
                .map(|issue| issue.wake_admission_message().to_owned())
                .or(live_status_note)
        })
    };
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(spacing::XXS))
        .child(properties)
        .when_some(notice, |header, notice| {
            header.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(notice),
            )
        })
}
