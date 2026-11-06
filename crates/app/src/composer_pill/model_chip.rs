//! Anchored model picker using the same cached-menu lifecycle as the workspace switcher.
use gpui::{Anchor, AnyElement, Focusable, Window, div, prelude::*, px};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
    spinner::Spinner,
};

use super::{
    CHIP_LABEL_MAX_CHARS, CHIP_LABEL_MAX_WIDTH, CHIP_MAX_WIDTH, ComposerPill, ModelChipState,
    ModelFocusTarget, UnavailablePickerPolicy, model_menu,
};
use crate::theme::{CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, Theme, spacing};

const CHIP_STABLE_WIDTH: f32 = CHIP_LABEL_MAX_WIDTH + ICON_SIZE_SM + spacing::ICON_GAP * 2.0;

fn model_trigger(
    id: String,
    label: &str,
    stable_width: bool,
    quiet: bool,
    theme: &Theme,
) -> Button {
    Button::new(id.clone())
        .accessibility_id(id)
        .debug_selector(|| "model-menu-trigger-button".to_owned())
        .accessibility_label(format!("Model: {label}"))
        .tooltip("Change model")
        .icon(IconName::Cpu)
        .label(crate::format::ellipsize(label, CHIP_LABEL_MAX_CHARS))
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .h(px(CONTROL_HEIGHT_SM))
        .max_w(px(CHIP_MAX_WIDTH))
        .when(stable_width, |this| this.w(px(CHIP_STABLE_WIDTH)))
        .min_w_0()
        .flex_shrink_1()
        .px(px(spacing::ICON_GAP))
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .border_1()
        .border_color(if quiet {
            theme.border.opacity(0.)
        } else {
            theme.border
        })
        .when(quiet, |button| {
            button.hover(|style| style.border_color(theme.border))
        })
        .focus_visible(|style| style.border_color(theme.focus))
        .dropdown_caret(true)
        .tab_stop(false)
}

fn inactive_model_chip(
    id: String,
    label: &str,
    state: ModelChipState,
    stable_width: bool,
    quiet: bool,
    theme: &Theme,
) -> AnyElement {
    let unavailable = state == ModelChipState::Unavailable && !quiet;
    let color = if unavailable {
        theme.status_waiting
    } else {
        theme.text_muted
    };
    let icon = if state == ModelChipState::Loading {
        Spinner::new()
            .xsmall()
            .color(theme.text_muted.into())
            .into_any_element()
    } else if unavailable {
        Icon::new(IconName::TriangleAlert)
            .size(px(ICON_SIZE_SM))
            .text_color(theme.status_waiting)
            .into_any_element()
    } else {
        Icon::new(IconName::Cpu)
            .size(px(ICON_SIZE_SM))
            .text_color(color)
            .into_any_element()
    };
    div()
        .id(id)
        .debug_selector(|| "model-menu-trigger-button".to_owned())
        .aria_label(label.to_owned())
        .role(gpui::Role::Status)
        .h(px(CONTROL_HEIGHT_SM))
        .max_w(px(CHIP_MAX_WIDTH))
        .when(stable_width, |this| this.w(px(CHIP_STABLE_WIDTH)))
        .min_w_0()
        .flex_shrink_1()
        .flex()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .px(px(spacing::ICON_GAP))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if unavailable {
            theme.status_waiting
        } else {
            theme.border
        })
        .text_size(px(META_SIZE))
        .text_color(color)
        .child(icon)
        .child(
            div()
                .min_w_0()
                .max_w(px(CHIP_LABEL_MAX_WIDTH))
                .overflow_hidden()
                .text_ellipsis()
                .child(label.to_owned()),
        )
        .into_any_element()
}

fn model_chip_label(state: ModelChipState, model: &str) -> String {
    match state {
        ModelChipState::Loading if model.trim().is_empty() => "Loading model…".to_owned(),
        ModelChipState::Unavailable if model == "Saved model unavailable" => "No model".to_owned(),
        _ if model.trim().is_empty() || model == "Model unknown" => "No model".to_owned(),
        _ => model.to_owned(),
    }
}

struct ModelChipPresentation {
    label: String,
    can_open: bool,
}

#[derive(Clone, Copy)]
struct ModelChipFocusActions {
    model_picker_enabled: bool,
    has_model_menu_handler: bool,
    has_provider_settings_handler: bool,
    unavailable_picker_policy: UnavailablePickerPolicy,
}

fn restore_model_chip_focus(
    state: &std::rc::Rc<std::cell::Cell<ModelChipState>>,
    actions: ModelChipFocusActions,
    return_focus: &gpui::FocusHandle,
    provider_focus: &gpui::FocusHandle,
    editor: &gpui::Entity<gpui_component::input::TextareaState>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let focus_target = super::model_focus_target(
        state.get(),
        actions.model_picker_enabled,
        actions.has_model_menu_handler,
        actions.has_provider_settings_handler,
        actions.unavailable_picker_policy,
    );
    match focus_target {
        Some(ModelFocusTarget::Picker) => {
            return_focus.focus(window, cx);
        }
        Some(ModelFocusTarget::ProviderSettings) => {
            provider_focus.focus(window, cx);
        }
        None => {
            editor.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
}

impl ComposerPill {
    fn model_chip_presentation(&self) -> ModelChipPresentation {
        let state = self.props.model_chip_state;
        self.props.focus_handles.model_chip_state.set(state);
        ModelChipPresentation {
            label: model_chip_label(state, &self.props.model),
            can_open: self.model_menu_actionable(),
        }
    }

    fn handle_model_menu_key(
        event: &gpui::KeyDownEvent,
        open: bool,
        can_open: bool,
        handler: Option<&super::ModelMenuOpenListener>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        if !event.is_held
            && !open
            && can_open
            && matches!(event.keystroke.key.as_str(), "enter" | "down" | "space")
            && let Some(handler) = handler
        {
            handler(&true, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn model_chip(&self, window: &Window, theme: &Theme) -> AnyElement {
        let id = format!("{}.model", self.props.id_prefix);
        let presentation = self.model_chip_presentation();
        let quiet = self.props.model_status_quiet
            || self.unavailable_picker_policy() == UnavailablePickerPolicy::KeepPicker;
        if !presentation.can_open {
            let mut chip = inactive_model_chip(
                id,
                &presentation.label,
                self.props.model_chip_state,
                self.props.reserve_model_status_line,
                quiet,
                theme,
            );
            if self.props.model_chip_state == ModelChipState::Unavailable
                && self.props.reserve_model_status_line
                && !quiet
            {
                let focus = &self.props.focus_handles.model;
                chip = div()
                    .min_w_0()
                    .flex_shrink_1()
                    .track_focus(focus)
                    .tab_stop(true)
                    .focus(|style| {
                        style
                            .border_1()
                            .border_color(theme.focus)
                            .rounded(px(CONTROL_RADIUS))
                    })
                    .child(crate::theme::focus_ring(chip, focus, window, theme))
                    .into_any_element();
            }
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(spacing::XS))
                .min_w_0()
                .flex_shrink_1()
                .child(chip);
            if self.props.model_chip_state == ModelChipState::Unavailable
                && self.props.reserve_model_status_line
                && !quiet
                && let Some(sign_in) = self.provider_settings_control(window, theme, true)
            {
                row = row.child(sign_in);
            }
            return row.into_any_element();
        }
        let chip = self.active_model_chip(
            &id,
            &presentation.label,
            presentation.can_open,
            quiet,
            window,
            theme,
        );
        if self.props.model_chip_state == ModelChipState::Unavailable
            && self.props.reserve_model_status_line
            && !quiet
            && let Some(sign_in) = self.provider_settings_control(window, theme, true)
        {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(spacing::XS))
                .min_w_0()
                .child(chip)
                .child(sign_in)
                .into_any_element()
        } else {
            chip
        }
    }

    fn model_chip_focus_actions(&self) -> ModelChipFocusActions {
        ModelChipFocusActions {
            model_picker_enabled: self.props.model_picker_enabled,
            has_model_menu_handler: self.handlers.model_menu_open.is_some(),
            has_provider_settings_handler: self.handlers.open_provider_settings.is_some(),
        }
    }

    fn active_model_chip(
        &self,
        id: &str,
        label: &str,
        can_open: bool,
        quiet: bool,
        window: &Window,
        theme: &Theme,
    ) -> AnyElement {
        let choices = self.props.model_choices.clone();
        let status = self.props.model_menu_status.clone();
        let open = self.props.model_menu_open;
        let handler = self.handlers.model_choice.clone();
        let open_handler = self.handlers.model_menu_open.clone();
        let focus = self.props.focus_handles.model.clone();
        let trigger = model_trigger(
            id.to_owned(),
            label,
            self.props.reserve_model_status_line,
            quiet,
            theme,
        );
        let return_focus = focus.clone();
        let provider_focus = self.props.focus_handles.provider_settings.clone();
        let focus_state = self.props.focus_handles.model_chip_state.clone();
        let focus_actions = self.model_chip_focus_actions();
        let editor = self.props.editor.clone();
        let row_theme = *theme;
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
                                restore_model_chip_focus(
                                    &focus_state,
                                    focus_actions,
                                    &return_focus,
                                    &provider_focus,
                                    &editor,
                                    window,
                                    cx,
                                );
                            }
                        },
                    )
                    .detach();
                *content_menu.borrow_mut() = Some(menu.clone());
                menu
            });
        self.model_menu_keyboard_wrapper(id, can_open, popover, &focus, window, theme)
    }

    fn model_menu_keyboard_wrapper(
        &self,
        id: &str,
        can_open: bool,
        popover: Popover,
        focus: &gpui::FocusHandle,
        window: &Window,
        theme: &Theme,
    ) -> AnyElement {
        let open = self.props.model_menu_open;
        let keyboard_open = self.handlers.model_menu_open.clone();
        div()
            .id(format!("{id}.keyboard"))
            .min_w_0()
            .flex_shrink_1()
            .on_key_down(move |event, window, cx| {
                Self::handle_model_menu_key(
                    event,
                    open,
                    can_open,
                    keyboard_open.as_ref(),
                    window,
                    cx,
                );
            })
            .child(crate::theme::focus_ring(popover, focus, window, theme))
            .into_any_element()
    }

    pub(super) fn provider_settings_control(
        &self,
        window: &Window,
        theme: &Theme,
        outline: bool,
    ) -> Option<AnyElement> {
        let handler = self.handlers.open_provider_settings.clone()?;
        let key_handler = handler.clone();
        let focus = &self.props.focus_handles.provider_settings;
        let button_id = format!("{}.provider-sign-in", self.props.id_prefix);
        let button = Button::new(button_id.clone())
            .accessibility_id(button_id)
            .debug_selector(|| "model-sign-in-button".to_owned())
            .accessibility_label("Sign in")
            .label("Sign in")
            .small()
            .when(outline, gpui_component::button::Button::outline)
            .when(!outline, gpui_component::button::ButtonVariants::ghost)
            .rounded(px(CONTROL_RADIUS))
            .h(px(CONTROL_HEIGHT_SM))
            .px(px(spacing::SM))
            .text_size(px(META_SIZE))
            .text_color(theme.text)
            .tab_stop(false)
            .on_click(move |event, window, cx| handler(event, window, cx));
        Some(
            div()
                .flex_shrink_0()
                .track_focus(focus)
                .tab_stop(true)
                .focus(|style| {
                    style
                        .border_1()
                        .border_color(theme.focus)
                        .rounded(px(CONTROL_RADIUS))
                })
                .on_key_down(move |event, window, cx| {
                    if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        key_handler(&gpui::ClickEvent::default(), window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .child(crate::theme::focus_ring(button, focus, window, theme))
                .into_any_element(),
        )
    }

    fn model_chip_focus_actions(&self) -> ModelChipFocusActions {
        ModelChipFocusActions {
            model_picker_enabled: self.props.model_picker_enabled,
            has_model_menu_handler: self.handlers.model_menu_open.is_some(),
            has_provider_settings_handler: self.handlers.open_provider_settings.is_some(),
            unavailable_picker_policy: self.unavailable_picker_policy(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::model_chip_label;
    use crate::composer_pill::ModelChipState;

    #[test]
    fn model_chip_keeps_the_saved_label_and_uses_no_model_for_unavailable_selection() {
        assert_eq!(
            model_chip_label(ModelChipState::Ready, "gpt-6-luna"),
            "gpt-6-luna"
        );
        assert_eq!(
            model_chip_label(ModelChipState::Unavailable, "gpt-6-luna"),
            "gpt-6-luna"
        );
        assert_eq!(
            model_chip_label(ModelChipState::Unavailable, "Saved model unavailable"),
            "No model"
        );
        assert_eq!(
            model_chip_label(ModelChipState::Ready, "Model unknown"),
            "No model"
        );
        assert_eq!(
            model_chip_label(ModelChipState::Loading, "Loading model…"),
            "Loading model…"
        );
    }
}
