use gpui::{ClipboardItem, Context, Window, div, prelude::*, px};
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
        let project_name = self
            .project_seat
            .as_ref()
            .map(|(project, _)| project.project_name());
        let title = breadcrumb_title(
            project_name,
            self.header_details.pod_name.as_deref(),
            &seat.display_name,
        );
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
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(TITLE_SIZE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(cx.hull_theme().text)
                                    .child(title),
                            )
                            .child(status)
                            .when_some(stop_action, gpui::ParentElement::child)
                            .child(overflow),
                    )
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .child(metadata),
                    ),
            )
            .into_any_element()
    }
}

fn breadcrumb_title(project: Option<&str>, pod: Option<&str>, seat: &str) -> String {
    let mut segments = Vec::with_capacity(3);
    for label in [project, pod].into_iter().flatten() {
        if !label.trim().is_empty() {
            segments.push(label);
        }
    }
    if !seat.trim().is_empty() {
        segments.push(seat);
    }
    segments.join(" / ")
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
    use super::{breadcrumb_title, header_role, model_label};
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
    fn seat_breadcrumb_omits_an_unresolved_pod_without_a_placeholder() {
        assert_eq!(
            breadcrumb_title(Some("Project"), Some("Design"), "Builder"),
            "Project / Design / Builder"
        );
        assert_eq!(
            breadcrumb_title(Some("Project"), None, "Builder"),
            "Project / Builder"
        );
        assert_eq!(
            breadcrumb_title(Some("Project"), Some("  "), "Builder"),
            "Project / Builder"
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
