//! The chips beside the model: a checked list each for reasoning effort and speed.
use gpui::{Anchor, Context, DismissEvent, Focusable, IntoElement, WeakEntity, prelude::*, px};
use gpui_component::{
    Disableable as _, Selectable as _,
    menu::{PopupMenu, PopupMenuItem},
};
use hull_runtime::{ProviderEffort, RouteId};

use super::{Composer, ComposerEvent};

use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT_SM, spacing};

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
            letters
                .next()
                .map_or_default(|first| first.to_uppercase().chain(letters).collect())
        }
    }
}

/// Asks for the change, unless the menu outlived the model it was opened for or a save or send is
/// under way.
fn choose(
    composer: &mut Composer,
    setting: Setting,
    (route, model): (RouteId, &str),
    choice: Option<String>,
    cx: &mut Context<Composer>,
) {
    let (shown, saving) = match setting {
        Setting::Effort => (&composer.status.effort, composer.status.effort_saving),
        Setting::Speed => (&composer.status.speed, composer.status.speed_saving),
    };
    if !saving
        && !composer.status.sending
        && composer.status.model == model
        && shown.as_ref().is_some_and(|(current, _)| *current == route)
    {
        cx.emit(match setting {
            Setting::Effort => ComposerEvent::EffortChanged(route, choice),
            Setting::Speed => ComposerEvent::SpeedChanged(route, choice),
        });
    }
}

fn setting_menu(
    mut menu: PopupMenu,
    setting: Setting,
    (route, model): (&RouteId, &str),
    saved: &Option<String>,
    choices: &[Choice],
    composer: &WeakEntity<Composer>,
) -> PopupMenu {
    let (name, width) = match setting {
        Setting::Effort => ("Reasoning effort", EFFORT_MENU_WIDTH),
        Setting::Speed => ("Speed", SPEED_MENU_WIDTH),
    };
    menu = menu
        .accessibility_label(name)
        .min_w(px(width))
        .max_w(px(width))
        .scrollable(true);
    choices.iter().fold(menu, |menu, choice| {
        let (label, cost) = (choice.label.clone(), choice.cost);
        let item = match cost {
            None => PopupMenuItem::new(label),
            Some(cost) => {
                let spoken = format!("{label}, {cost}");
                PopupMenuItem::element(move |_, cx| {
                    gpui::div()
                        .flex_1()
                        .flex()
                        .justify_between()
                        .child(label.clone())
                        .child(
                            gpui::div()
                                .text_color(cx.hull_theme().text_muted)
                                .child(cost),
                        )
                })
                .accessibility_label(spoken)
            }
        };
        let (composer, route, model) = (composer.clone(), route.clone(), model.to_owned());
        let value = choice.value.clone();
        menu.item(
            item.checked(*saved == choice.value)
                .on_click(move |_, _, cx| {
                    composer
                        .update(cx, |composer, cx| {
                            choose(
                                composer,
                                setting,
                                (route.clone(), &model),
                                value.clone(),
                                cx,
                            );
                        })
                        .ok();
                }),
        )
    })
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
                || saved.as_deref().map_or_default(effort_label),
                |choice| choice.label.clone(),
            );
        let (name, tooltip, suffix, disabled, focus) = match setting {
            Setting::Effort => (
                "Effort",
                "Change reasoning effort",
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
        let (route, model) = (route.clone(), self.status.model.clone());
        let composer = cx.weak_entity();
        let disabled = disabled || self.status.sending;
        let id = format!("{}.{suffix}", self.config.id_prefix);
        let trigger = super::model_chip::picker_trigger(
            id.clone(),
            crate::components::ActionVariant::Selector,
        )
        .label(current.clone())
        .text_color(cx.hull_theme().text)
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
                        let menu = PopupMenu::build(window, cx, |menu, _, _| {
                            setting_menu(
                                menu,
                                setting,
                                (&route, &model),
                                &saved,
                                &choices,
                                &composer,
                            )
                        });
                        let focus_menu = menu.downgrade();
                        let focus_popover = popover.clone();
                        let starting_focus = window.focused(cx);
                        let owner = composer.clone();
                        window.on_next_frame(move |window, cx| {
                            let (Some(menu), Some(popover)) =
                                (focus_menu.upgrade(), focus_popover.upgrade())
                            else {
                                return;
                            };
                            let focus = menu.focus_handle(cx);
                            if popover.read(cx).is_open()
                                && popover.focus_handle(cx).contains(&focus, window)
                                && owner.upgrade().is_some()
                                && window.focused(cx) == starting_focus
                            {
                                focus.focus(window, cx);
                            }
                        });
                        let return_focus = return_focus.clone();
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
