//! Anchored model picker using the same cached-menu lifecycle as the workspace switcher.
use gpui::{Anchor, AnyElement, Focusable, Window, div, prelude::*, px};
use gpui_component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{PopupMenu, PopupMenuItem},
    popover::Popover,
};

use super::{CHIP_MAX_WIDTH, ComposerPill, model_menu, truncate_chip_label};
use crate::theme::{CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, Theme, spacing};

fn model_trigger(id: String, label: &str, theme: &Theme) -> Button {
    Button::new(id.clone())
        .accessibility_id(id)
        .accessibility_label(format!("Model: {label}"))
        .tooltip("Choose the model for this seat")
        .icon(IconName::Cpu)
        .label(truncate_chip_label(label))
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .h(px(CONTROL_HEIGHT_SM))
        .max_w(px(CHIP_MAX_WIDTH))
        .px(px(spacing::ICON_GAP))
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .border_1()
        .border_color(theme.border)
        .dropdown_caret(true)
        .tab_stop(false)
}

impl ComposerPill {
    pub(super) fn model_chip(&self, window: &Window, theme: &Theme) -> AnyElement {
        let id = format!("{}.model", self.props.id_prefix);
        let label = self.props.model.clone();
        let choices = self.props.model_choices.clone();
        let status = self.props.model_menu_status.clone();
        let open = self.props.model_menu_open;
        let handler = self.handlers.model_choice.clone();
        let open_handler = self.handlers.model_menu_open.clone();
        let focus = &self.props.focus_handles.model;
        let trigger = model_trigger(id.clone(), &label, theme);
        let return_focus = focus.clone();
        let row_theme = *theme;
        let keyboard_open = open_handler.clone();
        let content_menu = self.props.model_menu.clone();
        let open_menu = content_menu.clone();
        let popover = Popover::new(format!("{id}.popover"))
            .appearance(false)
            .trigger(trigger)
            .anchor(Anchor::BottomLeft)
            .open(open)
            .on_open_change(move |open, window, cx| {
                if !open {
                    *open_menu.borrow_mut() = None;
                }
                if let Some(handler) = &open_handler {
                    handler(open, window, cx);
                }
            })
            .content(move |_, window, cx| {
                if let Some(menu) = content_menu.borrow().clone() {
                    return menu;
                }
                let menu = PopupMenu::build(window, cx, {
                    let choices = choices.clone();
                    let handler = handler.clone();
                    let status = status.clone();
                    let action_focus = return_focus.clone();
                    move |mut menu, _, _| {
                        if let Some(status) = status {
                            menu = menu.item(model_menu::status_item(status, &row_theme));
                        }
                        for choice in choices {
                            menu = menu.item(model_menu::choice_item(
                                choice,
                                handler.clone(),
                                &row_theme,
                            ));
                        }
                        menu.separator()
                            .item(
                                PopupMenuItem::new("Open Settings")
                                    .action(Box::new(crate::keymap::OpenSettings)),
                            )
                            .label("Applies to the next turn")
                            .min_w(px(crate::theme::MODEL_MENU_MIN_WIDTH))
                            .max_w(px(crate::theme::MODEL_MENU_MAX_WIDTH))
                            .action_context(action_focus)
                    }
                });
                let focus_menu = menu.clone();
                window.on_next_frame(move |window, cx| {
                    focus_menu.focus_handle(cx).focus(window, cx);
                });
                let popover = cx.entity().downgrade();
                let return_focus = return_focus.clone();
                window
                    .subscribe(
                        &menu,
                        cx,
                        move |menu, _: &gpui::DismissEvent, window, cx| {
                            let restore_chip = menu.focus_handle(cx).contains_focused(window, cx);
                            if let Some(popover) = popover.upgrade() {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            }
                            if restore_chip {
                                return_focus.focus(window, cx);
                            }
                        },
                    )
                    .detach();
                *content_menu.borrow_mut() = Some(menu.clone());
                menu
            });
        let element = crate::theme::focus_ring(popover, focus, window, theme);
        div()
            .id(format!("{id}.keyboard"))
            .on_key_down(move |event, window, cx| {
                if !event.is_held
                    && !open
                    && matches!(event.keystroke.key.as_str(), "enter" | "down" | "space")
                    && let Some(handler) = &keyboard_open
                {
                    handler(&true, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(element)
            .into_any_element()
    }
}
