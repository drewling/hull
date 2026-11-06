//! Anchored model picker using the same cached-menu lifecycle as the workspace switcher.
use gpui::{Anchor, AnyElement, Focusable, Window, div, prelude::*, px};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    popover::Popover,
};

use super::{
    CHIP_LABEL_MAX_CHARS, CHIP_LABEL_MAX_WIDTH, CHIP_MAX_WIDTH, ComposerPill, ModelChipState,
    ModelFocusTarget, model_menu,
};
use crate::theme::{CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, Theme, spacing};

fn model_trigger(id: String, label: &str, quiet: bool, theme: &Theme) -> Button {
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
        .dropdown_caret(true)
        .tab_stop(false)
}

fn inactive_model_chip(id: String, label: &str, theme: &Theme) -> impl IntoElement {
    // The recovery notice already carries the warning, so the chip stays neutral.
    let color = theme.text_muted;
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
        .border_color(theme.border)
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
        let quiet = self.props.model_chip_state == ModelChipState::Unavailable
            && self.props.recovery_notice.as_ref().is_some_and(|notice| {
                notice
                    .actions
                    .iter()
                    .any(|action| action.label.starts_with("Sign in to "))
            });
        if !presentation.can_open {
            return inactive_model_chip(id, &presentation.label, theme).into_any_element();
        }
        self.active_model_chip(
            &id,
            &presentation.label,
            presentation.can_open,
            quiet,
            window,
            theme,
        )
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
        let trigger = model_trigger(id.to_owned(), label, quiet, theme);
        let return_focus = focus.clone();
        let provider_focus = self.props.focus_handles.provider_settings.clone();
        let focus_state = self.props.focus_handles.model_chip_state.clone();
        let focus_actions = ModelChipFocusActions {
            model_picker_enabled: self.props.model_picker_enabled,
            has_model_menu_handler: self.handlers.model_menu_open.is_some(),
            has_provider_settings_handler: self.handlers.open_provider_settings.is_some(),
        };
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
            .child(crate::theme::focus_ring(popover, &focus, window, theme))
            .into_any_element()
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
