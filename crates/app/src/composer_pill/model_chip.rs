//! Anchored model picker using the same cached-menu lifecycle as the workspace switcher.
use gpui::{Anchor, AnyElement, Focusable, Window, div, prelude::*, px};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
};

use super::{
    CHIP_LABEL_MAX_CHARS, CHIP_LABEL_MAX_WIDTH, CHIP_MAX_WIDTH, ComposerPill, ModelChipState,
    model_menu,
};
use crate::theme::{CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, Theme, spacing};

fn model_trigger(id: String, label: &str, theme: &Theme) -> Button {
    Button::new(id.clone())
        .accessibility_id(id)
        .debug_selector(|| "model-menu-trigger-button".to_owned())
        .accessibility_label(format!("Model: {label}"))
        .tooltip("Choose the model for this seat")
        .icon(IconName::Cpu)
        .label(crate::format::ellipsize(label, CHIP_LABEL_MAX_CHARS))
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .h(px(CONTROL_HEIGHT_SM))
        .max_w(px(CHIP_MAX_WIDTH))
        .min_w_0()
        .flex_shrink_1()
        .px(px(spacing::ICON_GAP))
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .border_1()
        .border_color(theme.border)
        .dropdown_caret(true)
        .tab_stop(false)
}

fn inactive_model_chip(id: String, label: &str, warning: bool, theme: &Theme) -> impl IntoElement {
    let color = if warning {
        theme.status_waiting
    } else {
        theme.text_muted
    };
    div()
        .id(id)
        .debug_selector(|| "model-menu-trigger-button".to_owned())
        .h(px(CONTROL_HEIGHT_SM))
        .max_w(px(CHIP_MAX_WIDTH))
        .min_w_0()
        .flex_shrink_1()
        .flex()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .px(px(spacing::ICON_GAP))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if warning { color } else { theme.border })
        .text_size(px(META_SIZE))
        .text_color(color)
        .child(Icon::new(IconName::Cpu).size(px(ICON_SIZE_SM)))
        .child(
            div()
                .min_w_0()
                .max_w(px(CHIP_LABEL_MAX_WIDTH))
                .overflow_hidden()
                .text_ellipsis()
                .child(label.to_owned()),
        )
}

impl ComposerPill {
    pub(super) fn model_chip(&self, window: &Window, theme: &Theme) -> AnyElement {
        let id = format!("{}.model", self.props.id_prefix);
        let state = self.props.model_chip_state;
        self.props.focus_handles.model_chip_state.set(state);
        let warning = state == ModelChipState::Unavailable;
        let label = if matches!(state, ModelChipState::Loading | ModelChipState::Unavailable) {
            "Model".to_owned()
        } else {
            self.props.model.clone()
        };
        let choices = self.props.model_choices.clone();
        let status = self.props.model_menu_status.clone();
        let open = self.props.model_menu_open;
        let can_open = self.model_menu_actionable();
        if !can_open {
            return inactive_model_chip(id, &label, warning, theme).into_any_element();
        }
        let handler = self.handlers.model_choice.clone();
        let open_handler = self.handlers.model_menu_open.clone();
        let focus = self.props.focus_handles.model.clone();
        let trigger = model_trigger(id.clone(), &label, theme).into_any_element();
        let return_focus = focus.clone();
        let provider_focus = self.props.focus_handles.provider_settings.clone();
        let focus_state = self.props.focus_handles.model_chip_state.clone();
        let has_picker_action = self.model_focus_target() == Some(super::ModelFocusTarget::Picker);
        let has_provider_settings_action = self.handlers.open_provider_settings.is_some();
        let editor = self.props.editor.clone();
        let row_theme = *theme;
        let keyboard_open = open_handler.clone();
        let content_menu = self.props.model_menu.clone();
        let open_menu = content_menu.clone();
        let popover = Popover::new(format!("{id}.popover"))
            .appearance(false)
            .trigger(trigger)
            .trigger_style(gpui::StyleRefinement::default().min_w_0().flex_shrink_1())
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
                let menu = cx.new(|cx| {
                    model_menu::ModelMenu::new(
                        choices.clone(),
                        status.clone(),
                        handler.clone(),
                        return_focus.clone(),
                        &row_theme,
                        cx,
                    )
                });
                let focus_menu = menu.clone();
                window.on_next_frame(move |window, cx| {
                    focus_menu.focus_handle(cx).focus(window, cx);
                });
                let popover = cx.entity().downgrade();
                let return_focus = return_focus.clone();
                let provider_focus = provider_focus.clone();
                let focus_state = focus_state.clone();
                let editor = editor.clone();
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
                                match focus_state.get() {
                                    ModelChipState::Ready if has_picker_action => {
                                        return_focus.focus(window, cx);
                                    }
                                    ModelChipState::Unavailable if has_provider_settings_action => {
                                        provider_focus.focus(window, cx);
                                    }
                                    _ => editor.read(cx).focus_handle(cx).focus(window, cx),
                                }
                            }
                        },
                    )
                    .detach();
                *content_menu.borrow_mut() = Some(menu.clone());
                menu
            });
        div()
            .id(format!("{id}.keyboard"))
            .min_w_0()
            .flex_shrink_1()
            .on_key_down(move |event, window, cx| {
                if !event.is_held
                    && !open
                    && can_open
                    && matches!(event.keystroke.key.as_str(), "enter" | "down" | "space")
                    && let Some(handler) = &keyboard_open
                {
                    handler(&true, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .child(crate::theme::focus_ring(popover, focus, window, theme))
            .into_any_element()
    }
}
