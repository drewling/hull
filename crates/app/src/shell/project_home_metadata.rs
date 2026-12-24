use super::ProjectLoadError::{Runtime, TaskFailed};
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::project_home::{ProjectHomeSeat, ProjectSeatStatus};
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
        // Seats that need the user lead the header.
        let confirmed = model.folder_issue.is_none() && model.recovery_issue.is_none();
        let seats = match &model.seats {
            ProjectHomeSection::Ready(seats) if confirmed => seats.as_slice(),
            _ => &[],
        };
        for (status, label, color) in [
            (
                ProjectSeatStatus::Waiting,
                "waiting on you",
                theme.status_waiting,
            ),
            (ProjectSeatStatus::Failed, "failed", theme.status_error),
            (
                ProjectSeatStatus::Interrupted,
                "interrupted",
                theme.status_waiting,
            ),
        ] {
            properties =
                properties.children(attention_button(model, seats, status, label, color, shell));
        }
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
                            .child(Icon::new(IconName::Folder))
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
                                .child(Icon::new(IconName::Folder))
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
                                ActionVariant::Default,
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
                let mut summary = format!("{seat_count} seat{seat_suffix}");
                if confirmed {
                    // Idle seats need no mention, and the ones needing the user already lead.
                    for (status, label) in [
                        (ProjectSeatStatus::Running, "working"),
                        (ProjectSeatStatus::Queued, "queued"),
                        (ProjectSeatStatus::Unknown, "status unknown"),
                    ] {
                        let count = seats
                            .iter()
                            .filter(|seat| model.seat_status(seat) == status)
                            .count();
                        if count > 0 {
                            summary.push_str(&format!(" · {count} {label}"));
                        }
                    }
                } else {
                    live_status_note = Some("Live status is unconfirmed.".to_owned());
                }
                properties = properties.child(summary);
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
                                ActionVariant::Default,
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
        if let Some(cost) = model.cost.and_then(|cost| {
            crate::format::cost_label(cost.cost_microusd, cost.responses, cost.priced_responses)
        }) {
            properties = properties.child(
                h_flex()
                    .gap(px(spacing::XXS))
                    .child(Icon::new(IconName::ChartPie))
                    .child(cost),
            );
        }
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

/// One text link for the seats in `status`, opening the first; nothing when there are none.
fn attention_button(
    model: &ProjectHomeModel,
    seats: &[ProjectHomeSeat],
    status: ProjectSeatStatus,
    label: &'static str,
    color: gpui::Rgba,
    shell: &gpui::WeakEntity<AppShell>,
) -> Option<impl IntoElement + use<>> {
    let mut matching = seats
        .iter()
        .filter(|seat| model.seat_status(seat) == status);
    let first = &matching.next()?.view;
    let text = match matching.count() {
        0 => format!("{} {label}", first.display_name),
        more => format!("{} {label}", more + 1),
    };
    let (seat, selection, weak) = (first.seat, model.selection, shell.clone());
    Some(
        action_button(
            format!("project-home-attention-{label}"),
            ActionVariant::Plain,
            ActionSize::Small,
        )
        // The hover fill reaches past the text, which stays in line with the title.
        .px(px(spacing::XS))
        .mx(px(-spacing::XS))
        .debug_selector(move || format!("project-home-attention-{label}"))
        .accessibility_label(format!("{text}. Open {}", first.display_name))
        .child(div().text_color(color).child(text))
        .on_click(move |_, window, cx| {
            // The view or window may already be closed.
            weak.update(cx, |shell, cx| {
                if shell.destination == AppDestination::ProjectHome
                    && shell
                        .project_home
                        .as_ref()
                        .is_some_and(|home| home.selection == selection)
                {
                    shell.open_seat(seat, None, window, cx);
                }
            })
            .ok();
        }),
    )
}
