use super::ProjectLoadError::{Runtime, TaskFailed};
use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::project_home::{ProjectHomeSeat, ProjectSeatStatus};
use crate::theme::ActiveHullTheme as _;
use gpui_component::v_flex;

/// The header's facts: only what needs the user or says something is happening. A quiet project
/// has none, so there is no line at all.
pub(super) fn project_home_metadata(
    model: Option<&ProjectHomeModel>,
    root_recovery_visible: bool,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<impl IntoElement + use<>> {
    let model = model?;
    let theme = cx.hull_theme();
    let confirmed = model.folder_issue.is_none() && model.recovery_issue.is_none();
    let seats = match &model.seats {
        ProjectHomeSection::Ready(seats) if confirmed => seats.as_slice(),
        _ => &[],
    };
    let mut facts: Vec<gpui::AnyElement> = Vec::new();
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
        facts.extend(
            attention_button(model, seats, status, label, color, shell)
                .map(IntoElement::into_any_element),
        );
    }
    let working = seats
        .iter()
        .filter(|seat| model.seat_status(seat) == ProjectSeatStatus::Running)
        .count();
    if working > 0 {
        facts.push(format!("{working} working").into_any_element());
    }
    if let Some(cost) = model.cost.and_then(|cost| {
        crate::format::cost_label(cost.cost_microusd, cost.responses, cost.priced_responses)
    }) {
        facts.push(cost.into_any_element());
    }
    if let ProjectHomeSection::Failed(error) = &model.metadata {
        let message = match error {
            ProjectLoadError::Busy => "Project data is busy",
            ProjectLoadError::ExecutorStopped => "Project data service stopped",
            Runtime(_) | TaskFailed(_) => "Couldn't load project data",
        };
        let (selection, read, weak) = (model.selection, model.metadata_read, shell.clone());
        facts.push(failed_read(
            "retry-project-home-metadata",
            message,
            !root_recovery_visible,
            move |_, _, cx| {
                weak.update(cx, |shell, cx| {
                    shell.retry_project_metadata(selection, read, cx)
                })
                .ok();
            },
        ));
    }
    if matches!(model.seats, ProjectHomeSection::Failed(_)) {
        let (selection, read, weak) = (model.selection, model.seats_read, shell.clone());
        facts.push(failed_read(
            "retry-project-home-seats",
            "Couldn't load seats",
            !root_recovery_visible,
            move |_, _, cx| {
                weak.update(cx, |shell, cx| {
                    shell.retry_project_seats(selection, read, cx)
                })
                .ok();
            },
        ));
    }
    let notice = if root_recovery_visible {
        None
    } else {
        model
            .recovery_issue
            .map(|issue| issue.wake_admission_message())
            .or(
                (!confirmed && matches!(model.seats, ProjectHomeSection::Ready(_)))
                    .then_some("Live status is unconfirmed."),
            )
    };
    if facts.is_empty() && notice.is_none() {
        return None;
    }
    let separated = facts.into_iter().enumerate().flat_map(|(index, fact)| {
        let dot = (index > 0).then(|| "·".into_any_element());
        dot.into_iter().chain([fact])
    });
    Some(
        v_flex()
            .w_full()
            .gap(px(spacing::XXS))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(
                h_flex()
                    .gap(px(spacing::XS))
                    .flex_wrap()
                    .children(separated),
            )
            .children(notice),
    )
}

/// What could not be read, with its Retry unless the folder notice already offers one.
fn failed_read(
    id: &'static str,
    message: &'static str,
    retryable: bool,
    retry: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    h_flex()
        .gap(px(spacing::XS))
        .child(message)
        .when(retryable, |row| {
            row.child(
                action_button(id, ActionVariant::Default, ActionSize::Small)
                    .label("Retry")
                    .on_click(retry),
            )
        })
        .into_any_element()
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
