use gpui::{Anchor, ClipboardItem, Context, Window, div, prelude::*, px, relative};
use gpui_component::{
    IconName, Selectable as _,
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
};

use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, ICON_SIZE, spacing};

use super::{RuntimeSeatView, SeatView};

const SEAT_ACTIONS_MENU_WIDTH: f32 = 176.0;

const HEADER_HEIGHT: f32 = 49.0;
const WORK_PLAN_VERTICAL_GAP: f32 = 25.0;

/// A header action: a round button as large as the composer's round controls.
pub(super) fn header_button(id: &'static str) -> gpui_component::button::Button {
    crate::components::action_button(
        id,
        crate::components::ActionVariant::Default,
        crate::components::ActionSize::Icon,
    )
}

#[derive(Default, Eq, PartialEq)]
pub(super) struct HeaderDetails {
    /// Who opened this chat from a handoff, shown as "Back to …".
    back_to: Option<String>,
    pod_name: Option<String>,
}

impl SeatView {
    pub(crate) fn set_header_details(&mut self, pod_name: Option<String>, cx: &mut Context<Self>) {
        let details = HeaderDetails {
            back_to: self.header_details.back_to.clone(),
            pod_name: pod_name.filter(|name| !name.trim().is_empty()),
        };
        if self.header_details != details {
            self.header_details = details;
            cx.notify();
        }
    }

    /// Shows "Back to {name}" while this chat was opened from that seat's handoff.
    pub(crate) fn set_back_to(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.header_details.back_to != name {
            self.header_details.back_to = name;
            cx.notify();
        }
    }

    fn render_back(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let name = self.header_details.back_to.as_ref()?;
        let label = format!("Back to {name}");
        Some(
            crate::components::link_action("seat-handoff-back", label)
                .flex_shrink_0()
                .icon(IconName::ArrowLeft)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(super::SeatViewEvent::Back)))
                .into_any_element(),
        )
    }

    fn render_seat_overflow(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let target = self.target;
        let seat = cx.weak_entity();
        // Only a project seat has a role prompt of its own.
        let instructions = self.project_seat.as_ref().map(|(project, seat)| {
            (
                project.host_data(),
                (project.project(), seat.seat, seat.display_name.clone()),
            )
        });
        let overflow = header_button("seat-overflow")
            .accessibility_id("seat-overflow")
            .accessibility_label("Seat actions")
            .icon(IconName::Ellipsis)
            .tooltip("Seat actions")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let menu = menu.min_w(px(SEAT_ACTIONS_MENU_WIDTH));
                let menu = match instructions.clone() {
                    Some((data, (project, seat_id, name))) => menu.item(
                        PopupMenuItem::new("Instructions…")
                            .icon(gpui_kit::assets::IconName::ScrollText)
                            .on_click(move |_, window, cx| {
                                super::instructions::open(
                                    data.clone(),
                                    (project, seat_id, &name),
                                    window,
                                    cx,
                                );
                            }),
                    ),
                    None => menu,
                };
                menu.item(
                    PopupMenuItem::new("Clear chat")
                        .icon(gpui_kit::assets::IconName::Eraser)
                        .on_click({
                            let seat = seat.clone();
                            move |_, _, cx| {
                                let Some(seat) = seat.upgrade() else { return };
                                seat.update(cx, |seat, cx| {
                                    if seat.active && seat.target == target {
                                        seat.clear_chat(cx);
                                    }
                                });
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new("Copy seat ID")
                        .icon(IconName::Copy)
                        .on_click({
                            let seat = seat.clone();
                            move |_, _, cx| {
                                let Some(seat) = seat.upgrade() else { return };
                                let seat = seat.read(cx);
                                if seat.active && seat.target == target {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        target.seat.to_string(),
                                    ));
                                }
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
            // The Hull chat has no header bar; its actions float top right where seats keep theirs.
            let hull_actions = (self.target.project.is_none()).then(|| {
                gpui::deferred(
                    div()
                        .absolute()
                        .top(px(spacing::XS))
                        .right(px(spacing::MD))
                        .child(self.render_seat_overflow(window, cx)),
                )
            });
            let back = self.render_back(cx).map(|back| {
                gpui::deferred(
                    div()
                        .absolute()
                        .top(px(spacing::XS))
                        .left(px(spacing::MD))
                        .child(back),
                )
            });
            return div()
                .w_full()
                .relative()
                .children(back)
                .children(hull_actions)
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
        let plan_trigger = self.render_plan_trigger(cx);
        let team_toggle = self.render_team_toggle(cx);
        // The open panel has its own close button.
        let files = (!self.file_preview.read(cx).is_open())
            .then(|| self.render_project_files_button(window, cx));
        let back = self.render_back(cx);
        let uncommitted = self.render_uncommitted(cx);
        let pull_request = self.render_pull_request(window, cx);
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
                    .children(back)
                    .child(title)
                    .children(uncommitted)
                    .children(pull_request)
                    .children(files)
                    .child(team_toggle)
                    .child(overflow)
                    // Last, so the plan popover's right edge sits at the header padding like FigCraft.
                    .when_some(plan_trigger, gpui::ParentElement::child),
            )
    }

    fn render_project_files_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let button = header_button("seat-project-files")
            .icon(gpui_kit::assets::IconName::Folder)
            .tab_stop(false)
            .accessibility_id("seat-project-files")
            .accessibility_label("Browse project files")
            .tooltip("Browse project files")
            .on_click(cx.listener(|this, _, window, cx| this.browse_project_files(window, cx)));
        crate::theme::focus_ring(button, &self.files_focus, window, cx).on_key_down(cx.listener(
            |this, event: &gpui::KeyDownEvent, window, cx| {
                if crate::components::is_plain_activation(event) {
                    this.browse_project_files(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            },
        ))
    }

    /// Focus moves to the button first, so closing the panel returns it here.
    pub(crate) fn browse_project_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files_focus.focus(window, cx);
        self.file_preview
            .update(cx, |preview, cx| preview.open_project_files(window, cx));
    }

    fn render_team_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tiled = self
            .team_tiles
            .as_ref()
            .is_some_and(|tiles| !tiles.read(cx).is_leaving());
        let label = if tiled {
            "Show one chat"
        } else {
            "Show team chats"
        };
        let tooltip = cx
            .try_global::<crate::keymap::KeymapState>()
            .and_then(|keymap| {
                crate::keymap::display_state_chord(crate::keymap::ActionId::ToggleTeamChats, keymap)
            })
            .map_or_else(|| label.to_owned(), |chord| format!("{label} ({chord})"));
        header_button("seat-team-chats")
            .selected(tiled)
            .accessibility_id("seat-team-chats")
            .accessibility_label(label)
            .tooltip(tooltip)
            .icon(gpui_kit::assets::IconName::LayoutGrid)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(super::SeatViewEvent::ToggleTeamChats)))
    }

    fn render_plan_trigger(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let todo = self.todo_view.as_ref()?;
        if !todo.read(cx).has_plan_trigger() {
            return None;
        }
        let open = self.todo_open;
        let todo_id = todo.entity_id();
        let target = self.target;
        let open_content = todo.clone();
        let scope = todo.read(cx).toast_scope.clone();
        let weak = cx.weak_entity();
        let trigger_owner = weak.clone();
        let owns_plan = move |view: &Self, opening: bool, cx: &gpui::App| {
            view.active
                && view.target == target
                && view.todo_view.as_ref().is_some_and(|todo| {
                    todo.entity_id() == todo_id && (!opening || todo.read(cx).has_plan_trigger())
                })
        };
        let button = header_button("seat-work-plan")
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
            .child(
                gpui::svg()
                    .path("seat/list-todo.svg")
                    .size(px(ICON_SIZE))
                    .text_color(cx.hull_theme().text_muted),
            );
        let popover = Popover::new(("seat-work-plan-popover", todo_id))
            .appearance(false)
            .trigger(button)
            .anchor(Anchor::TopRight)
            .offset(px(WORK_PLAN_VERTICAL_GAP))
            .overlay_closable(false)
            .open(open)
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                let todo = open_content.clone();
                // Dropping the popup or replacing its todo removes the subscription.
                window.use_keyed_state(
                    format!("seat-work-plan-dismiss-{:?}", todo.entity_id()),
                    cx,
                    move |window, cx| {
                        window.subscribe(&todo, cx, move |_, _: &gpui::DismissEvent, window, cx| {
                            if let Some(popover) = popover.upgrade() {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            }
                        })
                    },
                );
                scope
                    .popover_content(cx)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(open_content.clone())
            })
            .on_open_change(move |open, window, cx| {
                drop(weak.update(cx, |this, cx| {
                    if owns_plan(this, *open, cx) {
                        this.todo_open = *open;
                        if let Some(todo) = &this.todo_view {
                            todo.update(cx, |todo, cx| todo.set_popup_open(*open, window, cx));
                        }
                        // The popup has already taken focus; keep its root as the dismissal owner.
                        this.todo_popup_focus = open
                            .then(|| window.focused(cx))
                            .flatten()
                            .map(|focus| focus.downgrade());
                        cx.notify();
                    }
                }));
            });
        Some(
            div()
                .capture_any_mouse_down(move |event, _, cx| {
                    if event.button == gpui::MouseButton::Left
                        && !trigger_owner
                            .upgrade()
                            .is_some_and(|view| owns_plan(view.read(cx), !open, cx))
                    {
                        // Popover takes focus on mouse-down, before announcing the change.
                        cx.stop_propagation();
                    }
                })
                .child(popover)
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
                            .size(px(ICON_SIZE))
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
