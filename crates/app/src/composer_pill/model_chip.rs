//! Anchored model picker using the same cached-menu lifecycle as the workspace switcher.
use crate::theme::ActiveHullTheme as _;
use gpui::{Anchor, AnyElement, Context, Focusable, Window, div, prelude::*, px};
use gpui_component::{FocusableExt as _, Icon, IconName, button::Button, popover::Popover};
use std::rc::Rc;

use super::focus::{ModelFocusTarget, UnavailablePickerPolicy, model_focus_target};
use super::{
    CHIP_LABEL_MAX_CHARS, CHIP_LABEL_MAX_WIDTH, CHIP_MAX_WIDTH, Composer, ComposerEvent,
    ModelChipState, ModelChoiceTarget, ModelPickerChoice, model_menu,
};
use crate::theme::{
    CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE, spacing,
};

const CHIP_STABLE_WIDTH: f32 = CHIP_LABEL_MAX_WIDTH + ICON_SIZE_SM + spacing::ICON_GAP * 2.0;

pub(super) fn picker_trigger(id: String, transparent: bool) -> Button {
    use crate::components::{ActionSize, ActionVariant, action_button};
    let variant = if transparent {
        ActionVariant::Ghost
    } else {
        ActionVariant::Outline
    };
    action_button(id, variant, ActionSize::Small)
        .px(px(spacing::XS))
        .gap(px(spacing::ICON_GAP))
        .text_size(px(META_SIZE))
        .dropdown_caret(true)
        .focus_ring(false)
        .tab_stop(false)
}

fn is_model_status_trigger(state: ModelChipState, label: &str) -> bool {
    label != crate::model_picker::NO_MODEL_SELECTED
        && matches!(state, ModelChipState::Loading | ModelChipState::Unavailable)
}

fn model_trigger_radius(state: ModelChipState, label: &str) -> f32 {
    if is_model_status_trigger(state, label) && label != "Model unavailable" {
        CONTROL_RADIUS
    } else {
        CONTROL_HEIGHT_SM / 2.
    }
}

fn model_trigger(
    composer: &Composer,
    id: String,
    label: &str,
    (quiet, glass): (bool, bool),
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    let no_model = label == crate::model_picker::NO_MODEL_SELECTED;
    let provider = composer.status.model_provider.filter(|_| !no_model);
    let configured = !no_model
        && (composer.status.model_chip_state == ModelChipState::Ready || provider.is_some());
    let state = composer.status.model_chip_state;
    let unavailable = state == ModelChipState::Unavailable && label == "Model unavailable";
    let radius = model_trigger_radius(state, label);
    let transparent = quiet || glass || is_model_status_trigger(state, label);
    picker_trigger(id.clone(), transparent)
        .rounded(px(radius))
        .accessibility_id(id)
        .debug_selector(|| "model-menu-trigger-button".to_owned())
        .accessibility_label(format!("Model: {label}"))
        .tooltip("Change model")
        .when(!unavailable, |button| {
            button.icon(if no_model {
                Icon::new(gpui_kit::assets::IconName::Box)
            } else if let Some((path, ink)) =
                provider.and_then(|name| model_menu::provider_mark(name, theme))
            {
                Icon::empty().path(path).text_color(ink)
            } else {
                Icon::new(IconName::Cpu)
            })
        })
        .label(crate::format::ellipsize(label, CHIP_LABEL_MAX_CHARS))
        .max_w(px(CHIP_MAX_WIDTH))
        .when(composer.config.reserve_model_status_line, |this| {
            this.w(px(CHIP_STABLE_WIDTH))
        })
        .min_w_0()
        .flex_shrink_1()
        .text_color(if no_model || configured || unavailable {
            theme.text
        } else {
            theme.text_muted
        })
        .when(transparent, |button| {
            button.border_1().border_color(if quiet {
                theme.border.opacity(0.)
            } else if !no_model && state == ModelChipState::Unavailable && !unavailable {
                theme.status_waiting
            } else {
                theme.border
            })
        })
}

fn inactive_model_chip(
    id: String,
    label: &str,
    state: ModelChipState,
    stable_width: bool,
    quiet: bool,
    cx: &gpui::App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let unavailable = state == ModelChipState::Unavailable && !quiet;
    let color = if unavailable {
        theme.status_waiting
    } else {
        theme.text_muted
    };
    let icon = if state == ModelChipState::Loading {
        crate::hull_spinner::hull_spinner(crate::hull_spinner::HULL_SPINNER_INLINE_SIZE, true, cx)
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

struct ModelChipPresentation {
    label: String,
    can_open: bool,
}

#[derive(Clone, Copy)]
struct ModelChipFocusActions {
    has_model_menu: bool,
    has_provider_settings: bool,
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
    let focus_target = model_focus_target(
        state.get(),
        actions.has_model_menu,
        actions.has_provider_settings,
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

impl Composer {
    pub(crate) fn restore_model_focus(&self, window: &mut Window, cx: &mut gpui::App) {
        restore_model_chip_focus(
            &self.focus.model_chip_state,
            self.model_chip_focus_actions(),
            &self.focus.model,
            &self.focus.provider_settings,
            &self.editor,
            window,
            cx,
        );
    }

    fn model_chip_presentation(&self) -> ModelChipPresentation {
        let state = self.status.model_chip_state;
        self.focus.model_chip_state.set(state);
        let model = self.status.model.as_str();
        let label = match state {
            ModelChipState::Loading if model.trim().is_empty() => "Loading model…",
            _ if model.trim().is_empty() || model == "Model unknown" => "No model",
            _ => model,
        }
        .to_owned();
        ModelChipPresentation {
            label,
            can_open: self.model_focus_target() == Some(ModelFocusTarget::Picker),
        }
    }

    fn handle_model_menu_key(
        event: &gpui::KeyDownEvent,
        open: bool,
        can_open: bool,
        handler: &OpenListener,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        if !event.is_held
            && !open
            && can_open
            && matches!(event.keystroke.key.as_str(), "enter" | "down" | "space")
        {
            handler(&true, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn model_chip(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = format!("{}.model", self.config.id_prefix);
        let presentation = self.model_chip_presentation();
        let quiet = self.status.model_status_quiet
            || self.unavailable_picker_policy() == UnavailablePickerPolicy::KeepPicker;
        // Opening the picker starts a reload, but that must not replace the open popover.
        let refreshing_open_menu =
            self.status.model_menu_open && self.status.model_chip_state == ModelChipState::Loading;
        if !presentation.can_open && !refreshing_open_menu {
            let mut chip = inactive_model_chip(
                id,
                &presentation.label,
                self.status.model_chip_state,
                self.config.reserve_model_status_line,
                quiet,
                cx,
            );
            if self.status.model_chip_state == ModelChipState::Unavailable
                && self.config.reserve_model_status_line
                && !quiet
            {
                let focus = &self.focus.model;
                chip = div()
                    .min_w_0()
                    .flex_shrink_1()
                    .child(crate::theme::focus_ring(chip, focus, window, cx))
                    .into_any_element();
            }
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .min_w_0()
                .flex_shrink_0()
                .child(chip);
            if self.status.model_chip_state == ModelChipState::Unavailable
                && self.config.reserve_model_status_line
                && !quiet
                && let Some(sign_in) = self.provider_settings_control(window, true, cx)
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
            cx,
        );
        if self.status.model_chip_state == ModelChipState::Unavailable
            && self.config.reserve_model_status_line
            && !quiet
            && let Some(sign_in) = self.provider_settings_control(window, true, cx)
        {
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .min_w_0()
                .flex_shrink_0()
                .child(chip)
                .child(sign_in)
                .into_any_element()
        } else {
            chip
        }
    }

    pub(crate) fn ensure_model_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.model_menu.borrow().is_some() {
            return;
        }
        let handler: super::ModelChoiceListener =
            Rc::new(cx.listener(|_, target: &super::ModelChoiceTarget, _, cx| {
                cx.emit(ComposerEvent::ModelChanged(target.clone()));
            }));
        let return_focus = self.focus.model.clone();
        let menu = cx.new(|cx| {
            model_menu::ModelMenu::new(
                (
                    self.status.model_choices.clone(),
                    self.status.model_menu_status.clone(),
                    true,
                    Default::default(),
                ),
                Some(handler),
                Some(return_focus.clone()),
                window,
                cx,
            )
        });
        let menu_id = menu.entity_id();
        let focus_menu = menu.downgrade();
        let owner = cx.weak_entity();
        let starting_focus = window.focused(cx);
        window.on_next_frame(move |window, cx| {
            let current = owner.upgrade().is_some_and(|owner| {
                let composer = owner.read(cx);
                composer.status.model_menu_open
                    && composer
                        .status
                        .model_menu
                        .borrow()
                        .as_ref()
                        .is_some_and(|menu| menu.entity_id() == menu_id)
            });
            if current
                && window.focused(cx) == starting_focus
                && let Some(menu) = focus_menu.upgrade()
            {
                menu.focus_handle(cx).focus(window, cx);
            }
        });
        let cache = std::rc::Rc::downgrade(&self.status.model_menu);
        let open_handler = Self::open_listener(cx);
        let provider_focus = self.focus.provider_settings.clone();
        let focus_state = self.focus.model_chip_state.clone();
        let actions = self.model_chip_focus_actions();
        let editor = self.editor.clone();
        window
            .subscribe(
                &menu,
                cx,
                move |menu, _: &gpui::DismissEvent, window, cx| {
                    let current = cache.upgrade().is_some_and(|cache| {
                        cache
                            .borrow()
                            .as_ref()
                            .is_some_and(|current| current.entity_id() == menu.entity_id())
                    });
                    if !current {
                        return;
                    }
                    let restore = menu.focus_handle(cx).contains_focused(window, cx);
                    open_handler(&false, window, cx);
                    if restore {
                        restore_model_chip_focus(
                            &focus_state,
                            actions,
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
        *self.status.model_menu.borrow_mut() = Some(menu);
    }

    fn active_model_chip(
        &self,
        id: &str,
        label: &str,
        can_open: bool,
        quiet: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.status.model_menu_open;
        if open {
            self.ensure_model_menu(window, cx);
        }
        let open_handler = Self::open_listener(cx);
        let focus = self.focus.model.clone();
        #[cfg(target_os = "macos")]
        let glass = self.status.glow == super::ComposerGlow::Hull
            && self.status.model_chip_state == ModelChipState::Ready
            && label != crate::model_picker::NO_MODEL_SELECTED
            && can_open
            && super::control_glass::enabled(window);
        #[cfg(not(target_os = "macos"))]
        let glass = false;
        let mut trigger = model_trigger(self, id.to_owned(), label, (quiet, glass), cx);
        if self.status.compact_model_menu {
            let toggle = open_handler.clone();
            trigger = trigger.on_click(move |_, window, cx| toggle(&!open, window, cx));
            return self.model_menu_keyboard_wrapper(
                id,
                can_open,
                trigger.into_any_element(),
                &focus,
                window,
                cx,
            );
        }
        let return_focus = focus.clone();
        let provider_focus = self.focus.provider_settings.clone();
        let focus_state = self.focus.model_chip_state.clone();
        let focus_actions = self.model_chip_focus_actions();
        let editor = self.editor.clone();
        let content_menu = self.status.model_menu.clone();
        let open_menu = content_menu.clone();
        let close_focus = return_focus.clone();
        let close_provider_focus = provider_focus.clone();
        let close_focus_state = focus_state.clone();
        let close_editor = editor.clone();
        let fallback = content_menu
            .borrow()
            .as_ref()
            .map(|menu| menu.read(cx).fallback_scroll.clone())
            .unwrap_or_default();
        let menu_focus = content_menu
            .borrow()
            .as_ref()
            .map(|menu| menu.focus_handle(cx));
        let popover = Popover::new(format!("{id}.popover"))
            .notice_obstruction()
            .constrain_height(true)
            .minimum_chrome_height(px(CONTROL_HEIGHT * 2. + spacing::SM * 2.))
            .fallback_active(fallback.1)
            .appearance(false)
            .trigger(trigger)
            .trigger_style(gpui::StyleRefinement::default().min_w_0().flex_shrink_1())
            .anchor(Anchor::BottomLeft)
            .open(open)
            .when_some(menu_focus, |popover, focus| popover.track_focus(&focus))
            .on_open_change(move |open, window, cx| {
                if !open {
                    let restore = open_menu
                        .borrow()
                        .as_ref()
                        .is_some_and(|menu| menu.focus_handle(cx).contains_focused(window, cx));
                    *open_menu.borrow_mut() = None;
                    if restore {
                        restore_model_chip_focus(
                            &close_focus_state,
                            focus_actions,
                            &close_focus,
                            &close_provider_focus,
                            &close_editor,
                            window,
                            cx,
                        );
                    }
                }
                open_handler(open, window, cx);
            })
            .content(move |_, _, _| {
                content_menu.borrow().as_ref().map_or_else(
                    || div().into_any_element(),
                    |menu| menu.clone().into_any_element(),
                )
            });
        let trigger = popover.into_any_element();
        #[cfg(target_os = "macos")]
        let trigger = if glass {
            div()
                .relative()
                .min_w_0()
                .child(trigger)
                .child(super::control_glass::backplate(
                    format!("{id}.glass"),
                    CONTROL_HEIGHT_SM / 2.0,
                ))
                .into_any_element()
        } else {
            trigger
        };
        self.model_menu_keyboard_wrapper(id, can_open, trigger, &focus, window, cx)
    }

    fn model_menu_keyboard_wrapper(
        &self,
        id: &str,
        can_open: bool,
        trigger: AnyElement,
        focus: &gpui::FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.status.model_menu_open;
        let keyboard_open = Self::open_listener(cx);
        let search_available = offers_model_search(&self.status.model_choices);
        // Connect-only empty menus use the row chevron as guidance; keyboard hints are shown only
        // when the menu contains models to search and choose.
        let legend = (open && search_available && window.last_input_was_keyboard())
            .then(|| picker_legend(cx));
        div()
            .id(format!("{id}.keyboard"))
            .min_w_0()
            .flex_shrink_1()
            .flex()
            .flex_col()
            .items_start()
            .on_key_down(move |event, window, cx| {
                Self::handle_model_menu_key(event, open, can_open, &keyboard_open, window, cx);
            })
            .child(crate::components::inset_focus_control(
                trigger,
                focus,
                window,
                cx,
                (
                    model_trigger_radius(
                        self.status.model_chip_state,
                        &self.model_chip_presentation().label,
                    ),
                    !open,
                ),
            ))
            .when_some(legend, |column, legend| column.child(legend))
            .into_any_element()
    }

    pub(super) fn provider_settings_control(
        &self,
        window: &Window,
        outline: bool,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let theme = cx.hull_theme();
        if !self.config.provider_sign_in {
            return None;
        }
        let handler: super::Listener = Rc::new(|_, window, cx| {
            window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx);
        });
        let key_handler = handler.clone();
        let focus = &self.focus.provider_settings;
        let button_id = format!("{}.provider-sign-in", self.config.id_prefix);
        use crate::components::{ActionSize, ActionVariant, action_button};

        let variant = if outline {
            ActionVariant::Outline
        } else {
            ActionVariant::Ghost
        };
        let button = action_button(button_id.clone(), variant, ActionSize::Small)
            .accessibility_id(button_id)
            .debug_selector(|| "model-sign-in-button".to_owned())
            .accessibility_label("Connect")
            .label("Connect")
            .text_size(px(META_SIZE))
            .text_color(theme.text)
            .tab_stop(false)
            .on_click(move |event, window, cx| handler(event, window, cx));
        Some(
            crate::theme::focus_ring(button, focus, window, cx)
                .flex_shrink_0()
                .on_key_down(move |event, window, cx| {
                    if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        key_handler(&gpui::ClickEvent::default(), window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .into_any_element(),
        )
    }

    fn model_chip_focus_actions(&self) -> ModelChipFocusActions {
        ModelChipFocusActions {
            has_model_menu: self.config.show_model_chip,
            has_provider_settings: self.config.provider_sign_in,
            unavailable_picker_policy: self.unavailable_picker_policy(),
        }
    }
}

type OpenListener = Rc<dyn Fn(&bool, &mut Window, &mut gpui::App)>;

impl Composer {
    fn open_listener(cx: &Context<Self>) -> OpenListener {
        Rc::new(cx.listener(|_, open: &bool, _, cx| cx.emit(ComposerEvent::ModelMenuOpen(*open))))
    }
}

fn offers_model_search(choices: &[ModelPickerChoice]) -> bool {
    choices.iter().any(|choice| {
        matches!(
            choice.target,
            Some(ModelChoiceTarget::Configured(_) | ModelChoiceTarget::Catalog { .. })
        )
    })
}

/// Keyboard hints for the open picker, with search only when the menu contains model choices.
fn picker_legend(cx: &gpui::App) -> impl IntoElement {
    let hints = [("↑↓", "move"), ("↵", "select"), ("esc", "close")];
    let accessible_label =
        "Keys: up and down move, Return selects, Escape closes, Left goes to search";
    div()
        .id("model-picker-legend")
        .role(gpui::Role::Status)
        .aria_label(accessible_label)
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .pt(px(spacing::XXS))
        .px(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .children(hints.into_iter().map(|(keys, action)| {
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XXS))
                .child(keys)
                .child(action)
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::XXS))
                .child("←")
                .child("search"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_recovery_actions_do_not_advertise_model_search() {
        let connect = ModelPickerChoice {
            target: Some(ModelChoiceTarget::OpenSettings),
            ..Default::default()
        };
        let model = ModelPickerChoice {
            target: Some(ModelChoiceTarget::Catalog {
                source_route: hull_runtime::RouteId::from("route"),
                model: "model".to_owned(),
            }),
            ..Default::default()
        };

        assert!(!offers_model_search(&[connect]));
        assert!(offers_model_search(&[model]));
    }
}
