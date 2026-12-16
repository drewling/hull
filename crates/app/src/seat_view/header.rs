use gpui::{Anchor, ClipboardItem, Context, Window, div, prelude::*, px, relative};
use gpui_component::{
    IconName, Selectable as _,
    menu::{DropdownMenu, PopupMenuItem},
    popover::Popover,
};

use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, CONTROL_HEIGHT, INLINE_ICON_SIZE, META_SIZE, spacing};

use super::{RuntimeSeatView, SeatView};

const SEAT_ACTIONS_MENU_WIDTH: f32 = 176.0;

const HEADER_HEIGHT: f32 = 49.0;
const WORK_PLAN_VERTICAL_GAP: f32 = 25.0;

/// A header action: a round glass button as large as the composer's round controls.
pub(super) fn header_glass_button(id: &'static str) -> gpui_component::button::Button {
    crate::components::action_button(
        id,
        crate::components::ActionVariant::Selector,
        crate::components::ActionSize::Default,
    )
    .size(px(CONTROL_HEIGHT))
    .p_0()
    .rounded_full()
    .flex_none()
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
            crate::components::action_button(
                "seat-handoff-back",
                crate::components::ActionVariant::Quiet,
                crate::components::ActionSize::Small,
            )
            .flex_shrink_0()
            .icon(IconName::ArrowLeft)
            .label(label.clone())
            .accessibility_label(label)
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
        let overflow = header_glass_button("seat-overflow")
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
        let usage = crate::format::usage_label(&seat.usage);
        let plan_trigger = self.render_plan_trigger(cx);
        let team_toggle = self.render_team_toggle(cx);
        let back = self.render_back(cx);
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
                    .children(pull_request)
                    .when_some(usage, |header, usage| {
                        header.child(
                            div()
                                .flex_none()
                                .text_size(px(META_SIZE))
                                .text_color(cx.hull_theme().text_muted)
                                .child(usage),
                        )
                    })
                    // One right-aligned group after the usage text.
                    .child(team_toggle)
                    .child(overflow)
                    // Last, so the plan popover's right edge sits at the header padding like FigCraft.
                    .when_some(plan_trigger, gpui::ParentElement::child),
            )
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
        header_glass_button("seat-team-chats")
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
        let button = header_glass_button("seat-work-plan")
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
                    .size(px(INLINE_ICON_SIZE))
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
    #[gpui::test]
    fn work_plan_trigger_does_not_open_a_replacement_plan(cx: &mut gpui::TestAppContext) {
        use crate::seat_view::{
            SeatView, SeatViewTarget,
            tests::{SeatViewFocusHarness, catalog::scripted_model_fixture},
        };
        use gpui::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, px, size};

        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![]));
        let (runtime, data, target, seat, _) =
            scripted_model_fixture(root.path(), &executor, provider);
        let replacement_target = SeatViewTarget {
            seat: hull_core::SeatId::new(),
            ..target
        };
        let project = target.project.unwrap();
        executor
            .block_on(runtime.create_seat(
                project,
                replacement_target.seat,
                "Replacement".into(),
                "replacement".into(),
            ))
            .unwrap();
        let replacement = executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == replacement_target.seat)
            .unwrap();
        let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
            view: SeatView::new(
                data.host_data(),
                target,
                Some((data.clone(), seat)),
                window,
                cx,
            )
            .unwrap(),
        });
        window.simulate_resize(size(px(1000.), px(700.)));
        window.update(|window, cx| {
            let view = harness.read(cx).view.clone();
            // Reload in this update so the real trigger renders while the plan is Loading.
            let todo = view.read(cx).todo_view.clone().unwrap();
            todo.update(cx, |todo, cx| todo.refresh(window, cx));
            let press = |window: &mut gpui::Window, cx: &mut gpui::App| {
                let position = gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.visible() && item.label() == Some("Show work plan"))
                    .expect("mounted work plan trigger")
                    .bounds()
                    .center();
                window.dispatch_event(
                    MouseDownEvent {
                        position,
                        modifiers: Modifiers::default(),
                        button: MouseButton::Left,
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
            };
            window.draw(cx).clear(cx);
            view.update(cx, |view, cx| {
                view.set_target(
                    data.host_data(),
                    replacement_target,
                    Some((data.clone(), replacement)),
                    window,
                    cx,
                )
                .unwrap()
            });
            assert_ne!(view.read(cx).todo_view.as_ref(), Some(&todo));
            view.update(cx, |view, cx| view.focus_composer(window, cx));
            let focus_before_press = window.focused(cx).expect("replacement has live focus");
            press(window, cx);
            assert_eq!(
                window.focused(cx),
                Some(focus_before_press),
                "retained trigger must not steal replacement focus"
            );
            assert!(
                !view.read(cx).todo_open,
                "old trigger must not open the replacement plan"
            );
            window.draw(cx).clear(cx);
            press(window, cx);
            assert!(
                view.read(cx).todo_open,
                "fresh trigger still opens the current plan"
            );
        });
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }

    #[gpui::test]
    async fn copy_seat_id_does_not_write_after_the_displayed_seat_deactivates(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::seat_view::{
            SeatView,
            tests::{SeatViewFocusHarness, catalog::scripted_model_fixture},
        };
        use gpui::{
            ClipboardItem, InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
            px, size,
        };

        cx.executor().allow_parking();
        cx.update(crate::theme::init_test_app);
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let provider = std::sync::Arc::new(hull_runtime::testing::ScriptedProvider::new(vec![]));
        let (runtime, data, target, seat, _) =
            scripted_model_fixture(root.path(), &executor, provider);
        let (harness, window) = cx.add_window_view(|window, cx| SeatViewFocusHarness {
            view: SeatView::new(
                data.host_data(),
                target,
                Some((data.clone(), seat)),
                window,
                cx,
            )
            .unwrap(),
        });
        window.simulate_resize(size(px(1000.), px(700.)));
        for active in [true, false] {
            let trigger = window.update(|window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string("scratch sentinel".into()));
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.visible() && item.label() == Some("Seat actions"))
                    .expect("mounted Seat actions")
                    .bounds()
                    .center()
            });
            window.simulate_click(trigger, Modifiers::default());
            let items = crate::notification_test_support::wait_for_rendered_view(
                window,
                std::time::Duration::from_secs(5),
                |items| {
                    items
                        .iter()
                        .any(|item| item.visible() && item.label() == Some("Copy seat ID"))
                },
            )
            .await;
            let position = items
                .into_iter()
                .find(|item| item.visible() && item.label() == Some("Copy seat ID"))
                .unwrap()
                .bounds()
                .center();
            window.update(|window, cx| {
                window.dispatch_event(
                    MouseDownEvent {
                        position,
                        modifiers: Modifiers::default(),
                        button: MouseButton::Left,
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                if !active {
                    // The shell deactivates the previous SeatView when it mounts the next one.
                    harness
                        .read(cx)
                        .view
                        .clone()
                        .update(cx, |view, cx| view.set_active(false, cx));
                }
                window.dispatch_event(
                    MouseUpEvent {
                        position,
                        modifiers: Modifiers::default(),
                        button: MouseButton::Left,
                        click_count: 1,
                    }
                    .to_platform_input(),
                    cx,
                );
                let expected = if active {
                    target.seat.to_string()
                } else {
                    "scratch sentinel".into()
                };
                assert_eq!(
                    cx.read_from_clipboard().and_then(|item| item.text()),
                    Some(expected)
                );
            });
        }
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
    }
}
