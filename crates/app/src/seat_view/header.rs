use gpui::{Anchor, ClipboardItem, Context, Window, div, prelude::*, px, relative};
use gpui_component::{
    IconName,
    button::{ButtonCustomVariant, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
};

use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, INLINE_ICON_SIZE, META_SIZE, spacing};

use super::{RuntimeSeatView, SeatView};

const SEAT_ACTIONS_MENU_WIDTH: f32 = 176.0;

const HEADER_HEIGHT: f32 = 49.0;
const WORK_PLAN_HORIZONTAL_OFFSET: f32 = 43.0;
const WORK_PLAN_VERTICAL_GAP: f32 = 26.0;

#[derive(Default, Eq, PartialEq)]
pub(super) struct HeaderDetails {
    pod_name: Option<String>,
}

impl SeatView {
    pub(crate) fn set_header_details(&mut self, pod_name: Option<String>, cx: &mut Context<Self>) {
        let details = HeaderDetails {
            pod_name: pod_name.filter(|name| !name.trim().is_empty()),
        };
        if self.header_details != details {
            self.header_details = details;
            cx.notify();
        }
    }

    fn render_seat_overflow(&self, window: &Window, cx: &gpui::App) -> impl IntoElement {
        let seat_id = self.target.seat.to_string();
        let overflow = crate::components::action_button(
            "seat-overflow",
            crate::components::ActionVariant::IconSquare,
            crate::components::ActionSize::Default,
        )
        .accessibility_id("seat-overflow")
        .accessibility_label("Seat actions")
        .icon(IconName::Ellipsis)
        .tooltip("Seat actions")
        .dropdown_menu(move |menu, _, _| {
            menu.min_w(px(SEAT_ACTIONS_MENU_WIDTH)).item(
                PopupMenuItem::new("Copy seat ID")
                    .icon(IconName::Copy)
                    .on_click({
                        let seat_id = seat_id.clone();
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(seat_id.clone()));
                        }
                    }),
            )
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
                            .px(px(spacing::MD))
                            .py(px(spacing::XS))
                            .child(crate::away::status_badge(cx)),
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
        let usage = crate::format::usage_label(&seat.usage);
        let plan_trigger = self.render_plan_trigger(cx);
        let overflow = self.render_seat_overflow(window, cx);
        div()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(cx.hull_theme().border)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(spacing::MD))
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(title)
                    .when_some(usage, |header, usage| {
                        header.child(
                            div()
                                .flex_none()
                                .text_size(px(META_SIZE))
                                .text_color(cx.hull_theme().text_muted)
                                .child(usage),
                        )
                    })
                    .when_some(plan_trigger, gpui::ParentElement::child)
                    .child(overflow),
            )
    }

    fn render_plan_trigger(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let todo = self.todo_view.as_ref()?;
        if !todo.read(cx).has_plan_trigger() {
            return None;
        }
        let open = self.todo_open;
        let open_content = todo.clone();
        let weak = cx.weak_entity();
        let button = crate::components::action_button(
            "seat-work-plan",
            crate::components::ActionVariant::IconSquare,
            crate::components::ActionSize::Default,
        )
        .accessibility_id("seat-work-plan")
        .accessibility_label(if open {
            "Hide work plan"
        } else {
            "Show work plan"
        })
        .tooltip(if open {
            "Hide work plan"
        } else {
            "Show work plan"
        })
        .custom(ButtonCustomVariant::new(cx).hover(cx.hull_theme().raised.into()))
        .child(
            gpui::svg()
                .path("icons/list-todo.svg")
                .size(px(INLINE_ICON_SIZE))
                .text_color(cx.hull_theme().text_muted),
        );
        Some(
            Popover::new("seat-work-plan-popover")
                .constrain_height(true)
                .minimum_chrome_height(px(open_content.read(cx).minimum_chrome_height()))
                .fallback_active(open_content.read(cx).fallback_scroll.1.clone())
                .appearance(false)
                .trigger(button)
                .anchor(Anchor::TopRight)
                .offset(px(WORK_PLAN_VERTICAL_GAP))
                .horizontal_offset(px(WORK_PLAN_HORIZONTAL_OFFSET))
                .open(open)
                .content(move |_, window, cx| {
                    let popover = cx.entity().downgrade();
                    let todo = open_content.clone();
                    // Dropping the popup or replacing its todo removes the subscription.
                    window.use_keyed_state(
                        format!("seat-work-plan-dismiss-{:?}", todo.entity_id()),
                        cx,
                        move |window, cx| {
                            window.subscribe(
                                &todo,
                                cx,
                                move |_, _: &gpui::DismissEvent, window, cx| {
                                    if let Some(popover) = popover.upgrade() {
                                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    }
                                },
                            )
                        },
                    );
                    div()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(open_content.clone())
                })
                .on_open_change(move |open, _, cx| {
                    drop(weak.update(cx, |this, cx| {
                        this.todo_open = *open;
                        cx.notify();
                    }));
                })
                .into_any_element(),
        )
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
            .text_size(px(BODY_SIZE))
            .font_weight(gpui::FontWeight::MEDIUM)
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
                title = title.child(
                    div()
                        .flex_shrink_0()
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(cx.hull_theme().text_faint)
                        .child(" / "),
                );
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
                title = title.child(
                    div()
                        .flex_shrink_0()
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(cx.hull_theme().text_faint)
                        .child(" / "),
                );
            }
            let (path, tone) = crate::seat_symbol::seat_icon(seat.seat, seat.icon.as_deref());
            title = title.child(
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .max_w(relative(0.4))
                    .flex()
                    .items_center()
                    .gap(px(spacing::ICON_GAP))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(
                        gpui::svg()
                            .path(path)
                            .size(px(INLINE_ICON_SIZE))
                            .text_color(crate::seat_symbol::seat_tone(&cx.hull_theme(), tone)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(seat_name),
                    ),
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

#[cfg(test)]
mod tests {
    use super::breadcrumb_parts;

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
}
