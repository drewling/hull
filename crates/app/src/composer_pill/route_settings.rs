//! The chips beside the model: a checked list each for reasoning effort and speed.
use gpui::{
    Anchor, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, IntoElement, WeakEntity,
    Window, prelude::*, px,
};
use gpui_component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _};
use gpui_kit::TestSupportExt as _;
use hull_runtime::{ProviderEffort, RouteId};

use super::{Composer, ComposerEvent};

use crate::components::MenuStyle as _;
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT_SM, INLINE_ICON_SIZE, spacing};

const EFFORT_MENU_WIDTH: f32 = 160.0;
const SPEED_MENU_WIDTH: f32 = 200.0;

#[derive(Clone, Copy, PartialEq)]
enum Setting {
    Effort,
    Speed,
}

#[derive(Clone)]
struct Choice {
    /// The wire value; `None` is the default effort or the standard speed.
    value: Option<String>,
    label: String,
    /// What choosing it costs, shown quietly at the row's end.
    cost: Option<&'static str>,
}

/// How much of the plan a faster tier takes, from OpenAI's rate card.
fn speed_cost(tier: &str) -> Option<&'static str> {
    match tier {
        "priority" => Some("2x usage"),
        "ultrafast" => Some("6x+ usage"),
        _ => None,
    }
}

/// The words for a provider effort level. Levels Hull has no word for show with a capital.
fn effort_label(level: &str) -> String {
    match level {
        "xhigh" => "Extra High".to_owned(),
        "max" => "Max".to_owned(),
        _ => {
            let mut letters = level.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

struct SettingMenu {
    setting: Setting,
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    highlighted: Option<usize>,
    saved: Option<String>,
    /// The default, then each value the selected model advertises.
    choices: Vec<Choice>,
    route: RouteId,
    composer: WeakEntity<Composer>,
}

impl EventEmitter<DismissEvent> for SettingMenu {}

impl SettingMenu {
    fn choose(&self, choice: Option<String>, cx: &mut Context<Self>) {
        let route = self.route.clone();
        let setting = self.setting;
        drop(self.composer.update(cx, |composer, cx| {
            let (shown, saving) = match setting {
                Setting::Effort => (&composer.status.effort, composer.status.effort_saving),
                Setting::Speed => (&composer.status.speed, composer.status.speed_saving),
            };
            if !saving
                && !composer.status.sending
                && shown.as_ref().is_some_and(|(current, _)| *current == route)
            {
                cx.emit(match setting {
                    Setting::Effort => ComposerEvent::EffortChanged(route, choice),
                    Setting::Speed => ComposerEvent::SpeedChanged(route, choice),
                });
            }
        }));
        cx.emit(DismissEvent);
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers != gpui::Modifiers::default() {
            return;
        }
        match event.keystroke.key.as_str() {
            key @ ("up" | "down") => {
                self.highlighted = crate::list_nav::step_wrapping(
                    self.highlighted,
                    self.choices.len(),
                    key == "down",
                );
                cx.notify();
            }
            "enter" | "space" => {
                if let Some(choice) = self
                    .highlighted
                    .and_then(|index| self.choices.get(index))
                    .map(|choice| choice.value.clone())
                {
                    self.choose(choice, cx);
                }
            }
            "escape" => cx.emit(DismissEvent),
            _ => return,
        }
        if matches!(event.keystroke.key.as_str(), "up" | "down")
            && let Some(index) = self.highlighted
        {
            self.scroll.scroll_to_item(index);
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for SettingMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let (id, row_id, hover_id, name, width) = match self.setting {
            Setting::Effort => (
                "effort-menu",
                "effort-choice",
                "effort-choice-hover",
                "Reasoning effort",
                EFFORT_MENU_WIDTH,
            ),
            Setting::Speed => (
                "speed-menu",
                "speed-choice",
                "speed-choice-hover",
                "Speed",
                SPEED_MENU_WIDTH,
            ),
        };
        crate::components::composer_menu_shell(id, window, cx)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .w(px(width))
            .max_w_full()
            .role(gpui::Role::Menu)
            .aria_label(name)
            .test_support()
            .track_focus(&self.focus)
            .focusable()
            .capture_key_down(cx.listener(Self::key_down))
            .children(self.choices.iter().enumerate().map(|(index, row)| {
                let checked = self.saved == row.value;
                let choice = row.value.clone();
                let label = row.label.clone();
                let cost = row.cost;
                let highlighted = self.highlighted == Some(index);
                let keyboard = window.last_input_was_keyboard();
                crate::components::menu_row_button(
                    (row_id, index),
                    Some(checked),
                    cost.map_or_else(|| label.clone(), |cost| format!("{label}, {cost}")),
                )
                .menu_row_style()
                .px_0()
                .active(|row| row.bg(theme.selected))
                .child(
                    crate::components::composer_menu_row(highlighted && keyboard, cx)
                        .id((hover_id, index))
                        .justify_between()
                        .when(highlighted && !keyboard, |row| row.bg(theme.hover))
                        // The pointer moves the highlight, so Return chooses the row shown.
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.highlighted != Some(index) {
                                this.highlighted = Some(index);
                                cx.notify();
                            }
                        }))
                        .child(label.clone())
                        .child(
                            gpui::div()
                                .flex()
                                .items_center()
                                .gap(px(spacing::ICON_GAP))
                                .when_some(cost, |end, cost| {
                                    end.child(gpui::div().text_color(theme.text_muted).child(cost))
                                })
                                .when(checked, |end| {
                                    end.child(
                                        Icon::new(IconName::Check)
                                            .with_size(px(INLINE_ICON_SIZE))
                                            .text_color(theme.text),
                                    )
                                }),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(choice.clone(), cx);
                }))
            }))
    }
}

impl Composer {
    pub(super) fn effort_chip(
        &self,
        route: &RouteId,
        effort: Option<ProviderEffort>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let choices = std::iter::once(None)
            .chain(self.status.effort_levels.iter().cloned().map(Some))
            .map(|value| Choice {
                label: value
                    .as_deref()
                    .map_or_else(|| "Default".to_owned(), effort_label),
                value,
                cost: None,
            })
            .collect();
        self.setting_chip(Setting::Effort, route, effort, choices, cx)
    }

    pub(super) fn speed_chip(
        &self,
        route: &RouteId,
        speed: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let choices = std::iter::once(Choice {
            value: None,
            label: "Standard".to_owned(),
            cost: None,
        })
        .chain(self.status.speeds.iter().map(|tier| Choice {
            value: Some(tier.id.clone()),
            label: tier.name.clone(),
            cost: speed_cost(&tier.id),
        }))
        .collect();
        self.setting_chip(Setting::Speed, route, speed, choices, cx)
    }

    fn setting_chip(
        &self,
        setting: Setting,
        route: &RouteId,
        saved: Option<String>,
        choices: Vec<Choice>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        // A saved value the catalog no longer lists still shows, so it can be changed.
        let current = choices
            .iter()
            .find(|choice| choice.value == saved)
            .map_or_else(
                || saved.as_deref().map_or_else(String::new, effort_label),
                |choice| choice.label.clone(),
            );
        let (name, tooltip, suffix, disabled, focus) = match setting {
            Setting::Effort => (
                "Effort",
                "Change reasoning effort for this model route",
                "effort",
                self.status.effort_saving,
                &self.focus.effort,
            ),
            Setting::Speed => (
                "Speed",
                "Change how fast OpenAI answers this chat",
                "speed",
                self.status.speed_saving,
                &self.focus.speed,
            ),
        };
        let route = route.clone();
        let composer = cx.weak_entity();
        let disabled = disabled || self.status.sending;
        let id = format!("{}.{suffix}", self.config.id_prefix);
        let trigger = super::model_chip::picker_trigger(
            id.clone(),
            crate::components::ActionVariant::Selector,
        )
        .label(current.clone())
        .text_color(cx.hull_theme().text)
        .border_1()
        .border_color(cx.hull_theme().border)
        .accessibility_label(format!("{name}: {current}"))
        .tooltip(tooltip)
        .disabled(disabled);
        if disabled {
            return trigger.into_any_element();
        }
        let trigger_focus = focus.clone();
        let return_focus = trigger_focus.clone();
        gpui_kit::base::Popover::new(format!("{id}.popover"))
            .offset(px(spacing::XXS))
            .anchor(Anchor::BottomLeft)
            .trigger_with(move |open, window, cx| {
                crate::components::inset_focus_control(
                    trigger.open(open),
                    &trigger_focus,
                    window,
                    cx,
                    (CONTROL_HEIGHT_SM / 2., !open),
                )
                .into_any_element()
            })
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                window
                    .use_keyed_state(format!("{id}.menu"), cx, |window, cx| {
                        let menu = cx.new(|cx| SettingMenu {
                            setting,
                            focus: cx.focus_handle(),
                            scroll: gpui::ScrollHandle::new(),
                            highlighted: None,
                            saved,
                            choices: choices.clone(),
                            route,
                            composer,
                        });
                        let focus_menu = menu.downgrade();
                        let focus_popover = popover.clone();
                        let starting_focus = window.focused(cx);
                        window.on_next_frame(move |window, cx| {
                            let (Some(menu), Some(popover)) =
                                (focus_menu.upgrade(), focus_popover.upgrade())
                            else {
                                return;
                            };
                            let focus = menu.read(cx).focus.clone();
                            if popover.read(cx).is_open()
                                && popover.focus_handle(cx).contains(&focus, window)
                                && menu.read(cx).composer.upgrade().is_some()
                                && window.focused(cx) == starting_focus
                            {
                                focus.focus(window, cx);
                            }
                        });
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                if let Some(popover) = popover.upgrade()
                                    && popover.read(cx).is_open()
                                {
                                    let restore =
                                        popover.focus_handle(cx).contains_focused(window, cx);
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    if restore {
                                        return_focus.focus(window, cx);
                                    }
                                }
                            })
                            .detach();
                        menu
                    })
                    .read(cx)
                    .clone()
            })
            .into_any_element()
    }
}
