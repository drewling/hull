use gpui::{ClipboardItem, Context, Window, div, prelude::*, px, relative};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::TestSupportExt;

use crate::theme::ActiveHullTheme as _;
use crate::theme::{META_SIZE, TITLE_SIZE, spacing};

use super::{RuntimeSeatView, SeatView};

#[derive(Default, Eq, PartialEq)]
pub(super) struct HeaderDetails {
    role: Option<String>,
    pod_name: Option<String>,
}

impl SeatView {
    pub(crate) fn set_header_details(
        &mut self,
        role: Option<String>,
        pod_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let details = HeaderDetails {
            role,
            pod_name: pod_name.filter(|name| !name.trim().is_empty()),
        };
        if self.header_details != details {
            self.header_details = details;
            cx.notify();
        }
    }

    fn stop_action(&self, cx: &Context<Self>) -> Option<Button> {
        let run = self.active_run()?;
        let target = self.target;
        let stopping = self.stop_requested_for == Some((self.target, run));
        Some(
            Button::new("seat-view-stop-run")
                .accessibility_id("seat-view-stop-run")
                .debug_selector(|| "seat-view-stop-run".to_owned())
                .icon(IconName::Square)
                .label(if stopping { "Stopping…" } else { "Stop" })
                .accessibility_label("Stop current seat turn")
                .tooltip(if stopping {
                    "Waiting for the turn to stop"
                } else {
                    "Stop this turn (Esc)"
                })
                .small()
                .ghost()
                .disabled(stopping)
                .on_click(cx.listener(move |this, _, _, cx| this.stop_run(target, run, cx))),
        )
    }

    fn render_seat_overflow(&self, window: &Window, cx: &gpui::App) -> impl IntoElement {
        let seat_id = self.target.seat.to_string();
        let overflow = Button::new("seat-overflow")
            .accessibility_id("seat-overflow")
            .accessibility_label("Seat actions")
            .icon(IconName::Ellipsis)
            .small()
            .ghost()
            .tooltip("Seat actions")
            .dropdown_menu(move |menu, _, _| {
                menu.item(PopupMenuItem::new("Copy seat ID").on_click({
                    let seat_id = seat_id.clone();
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(seat_id.clone()));
                    }
                }))
            });
        crate::theme::focus_ring(div().child(overflow), &self.overflow_focus, window, cx)
    }

    pub(super) fn render_header(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(seat) = self.seat() else {
            return div()
                .w_full()
                .when(self.away, |view| {
                    view.child(
                        div()
                            .id("hull-away-status")
                            .role(gpui::Role::Status)
                            .aria_label("Away is on")
                            .px(px(spacing::MD))
                            .py(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().accent)
                            .child("Away is on")
                            .test_support(),
                    )
                })
                .into_any_element();
        };
        self.render_active_header(seat, window, cx)
            .into_any_element()
    }

    fn render_active_header(
        &self,
        seat: &RuntimeSeatView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let title = self.render_breadcrumb(seat, cx);
        let seat_status = crate::view_model::app_seat_status_for_view(seat);
        let status = div()
            .flex()
            .justify_center()
            .child(crate::components::status_chip(
                seat_status,
                format!("seat-view-status-{}", self.target.seat),
                cx,
            ))
            .into_any_element();
        let stop_action = self.stop_action(cx);
        let overflow = self.render_seat_overflow(window, cx);
        div()
            .w_full()
            .flex()
            .justify_center()
            .border_b_1()
            .border_color(cx.hull_theme().border)
            .child(
                div()
                    .w(px(crate::components::CHAT_COLUMN_MAX_WIDTH))
                    .max_w_full()
                    .min_w_0()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(spacing::SM))
                            .child(title)
                            .child(status)
                            .when_some(stop_action, gpui::ParentElement::child)
                            .child(overflow),
                    )
                    .child(self.render_header_metadata(seat, cx)),
            )
    }

    fn render_header_metadata(&self, seat: &RuntimeSeatView, cx: &mut Context<Self>) -> gpui::Div {
        let metadata = [
            self.header_details
                .role
                .as_deref()
                .and_then(|role| header_role(role, &seat.display_name)),
            model_label(seat).map(str::to_owned),
            crate::format::usage_label(&seat.usage),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        div()
            .w_full()
            .overflow_hidden()
            .text_ellipsis()
            .text_size(px(META_SIZE))
            .text_color(cx.hull_theme().text_muted)
            .child(metadata)
    }

    fn render_breadcrumb(&self, seat: &RuntimeSeatView, cx: &mut Context<Self>) -> gpui::Div {
        let project_name = self
            .project_seat
            .as_ref()
            .map(|(project, _)| project.project_name());
        let (project_name, pod_name, seat_name) = breadcrumb_parts(
            project_name,
            self.header_details.pod_name.as_deref(),
            &seat.display_name,
        );
        let mut title = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .text_size(px(TITLE_SIZE))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(cx.hull_theme().text);
        let mut has_segment = false;
        if let Some(project_name) = project_name {
            title = title.child(
                div()
                    .flex_initial()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(project_name),
            );
            has_segment = true;
        }
        if let Some(pod_name) = pod_name {
            if has_segment {
                title = title.child(div().flex_shrink_0().child(" / "));
            }
            title = title.child(
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .max_w(relative(0.3))
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(pod_name),
            );
            has_segment = true;
        }
        if let Some(seat_name) = seat_name {
            if has_segment {
                title = title.child(div().flex_shrink_0().child(" / "));
            }
            title = title.child(
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .max_w(relative(0.4))
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(seat_name),
            );
        }
        title
    }
}

fn breadcrumb_parts(
    project: Option<&str>,
    pod: Option<&str>,
    seat: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let project = project
        .filter(|label| !label.trim().is_empty())
        .map(str::to_owned);
    let pod = pod
        .filter(|label| !label.trim().is_empty())
        .map(str::to_owned);
    let seat = (!seat.trim().is_empty()).then(|| seat.to_owned());
    (project, pod, seat)
}

fn header_role(role: &str, seat_name: &str) -> Option<String> {
    let mut characters = role.chars();
    let role: String = characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    });
    (!role.eq_ignore_ascii_case(seat_name)).then_some(role)
}

/// The model a person recognises. The route identifier is internal, so only the model shows.
fn model_label(seat: &RuntimeSeatView) -> Option<&str> {
    match &seat.route_label {
        Ok(Some(label)) if !label.trim().is_empty() => Some(
            label
                .rsplit_once(" / ")
                .map_or(label.as_str(), |(_, model)| model),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{breadcrumb_parts, header_role, model_label};
    use hull_core::{
        ExecutionState, LastActivity, SeatAttention, SeatView as RuntimeSeatView, UsageSubject,
        UsageTotals, ViewError,
    };

    fn seat_with_route(route: &str) -> RuntimeSeatView {
        let seat = hull_core::SeatId::new();
        RuntimeSeatView {
            project: hull_core::ProjectId::new(),
            seat,
            pod: Err(ViewError::Unknown),
            display_name: "Seat".into(),
            execution: ExecutionState::Idle,
            attention: SeatAttention::None,
            current_task: Ok(None),
            current_run: Ok(None),
            route_label: Ok(Some(route.into())),
            last_activity: LastActivity::Unknown,
            usage: UsageTotals::empty(UsageSubject::Seat(seat)),
        }
    }

    #[test]
    fn seat_breadcrumb_keeps_pod_and_seat_separate_from_long_project_context() {
        let project = "A long project name that must not hide the active seat";
        let (project, pod, seat) = breadcrumb_parts(Some(project), Some("Review team"), "Reviewer");
        assert_eq!(
            project.as_deref(),
            Some("A long project name that must not hide the active seat")
        );
        assert_eq!(pod.as_deref(), Some("Review team"));
        assert_eq!(seat.as_deref(), Some("Reviewer"));
    }

    #[test]
    fn seat_breadcrumb_omits_unresolved_pods_without_placeholders() {
        assert_eq!(
            breadcrumb_parts(Some("Project"), Some("Design"), "Builder"),
            (
                Some("Project".to_owned()),
                Some("Design".to_owned()),
                Some("Builder".to_owned())
            )
        );
        assert_eq!(
            breadcrumb_parts(Some("Project"), None, "Builder"),
            (Some("Project".to_owned()), None, Some("Builder".to_owned()))
        );
        assert_eq!(
            breadcrumb_parts(Some("Project"), Some("  "), "Builder"),
            (Some("Project".to_owned()), None, Some("Builder".to_owned()))
        );
    }

    #[test]
    fn seat_header_capitalizes_roles_and_drops_one_the_name_repeats() {
        assert_eq!(
            header_role("designer", "Builder").as_deref(),
            Some("Designer")
        );
        assert_eq!(header_role("operator", "Lead").as_deref(), Some("Operator"));
        assert_eq!(header_role("designer", "Designer"), None);
        assert_eq!(header_role("Project lead", "project lead"), None);
    }

    #[test]
    fn seat_header_shows_the_model_not_the_internal_route_id() {
        assert_eq!(
            model_label(&seat_with_route("openai_siwc / test-model")),
            Some("test-model")
        );
        assert_eq!(
            model_label(&seat_with_route("test-model")),
            Some("test-model")
        );
    }
}
