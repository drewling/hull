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

struct EffortMenu {
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    highlighted: Option<usize>,
    effort: Option<ProviderEffort>,
    /// Default, then each level the selected model advertises.
    choices: Vec<(Option<ProviderEffort>, String)>,
    route: RouteId,
    composer: WeakEntity<Composer>,
}

impl EventEmitter<DismissEvent> for EffortMenu {}

impl EffortMenu {
    fn choose(&self, choice: Option<ProviderEffort>, cx: &mut Context<Self>) {
        let route = self.route.clone();
        drop(self.composer.update(cx, |composer, cx| {
            if !composer.status.effort_saving
                && !composer.status.sending
                && composer
                    .status
                    .effort
                    .as_ref()
                    .is_some_and(|(current, _)| *current == route)
            {
                cx.emit(ComposerEvent::EffortChanged(route, choice));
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
                if let Some((choice, _)) = self
                    .highlighted
                    .and_then(|index| self.choices.get(index))
                    .cloned()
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

impl Render for EffortMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        crate::components::composer_menu_shell("effort-menu", window, cx)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .w(px(EFFORT_MENU_WIDTH))
            .max_w_full()
            .role(gpui::Role::Menu)
            .aria_label("Reasoning effort")
            .test_support()
            .track_focus(&self.focus)
            .focusable()
            .capture_key_down(cx.listener(Self::key_down))
            .children(
                self.choices
                    .iter()
                    .enumerate()
                    .map(|(index, (choice, label))| {
                        let checked = &self.effort == choice;
                        let choice = choice.clone();
                        let highlighted = self.highlighted == Some(index);
                        let keyboard = window.last_input_was_keyboard();
                        crate::components::menu_row_button(
                            ("effort-choice", index),
                            Some(checked),
                            label.clone(),
                        )
                        .menu_row_style()
                        .px_0()
                        .active(|row| row.bg(theme.selected))
                        .child(
                            crate::components::composer_menu_row(highlighted && keyboard, cx)
                                .id(("effort-choice-hover", index))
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
                                .when(checked, |row| {
                                    row.child(
                                        Icon::new(IconName::Check)
                                            .with_size(px(INLINE_ICON_SIZE))
                                            .text_color(theme.text),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose(choice.clone(), cx);
                        }))
                    }),
            )
    }
}

impl Composer {
    pub(super) fn effort_chip(
        &self,
        route: &RouteId,
        effort: Option<ProviderEffort>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let current = effort
            .as_deref()
            .map_or_else(|| "Default".to_owned(), effort_label);
        let choices: Vec<_> = std::iter::once((None, "Default".to_owned()))
            .chain(
                self.status
                    .effort_levels
                    .iter()
                    .map(|level| (Some(level.clone()), effort_label(level))),
            )
            .collect();
        let route = route.clone();
        let composer = cx.weak_entity();
        let disabled = self.status.effort_saving || self.status.sending;
        let id = format!("{}.effort", self.config.id_prefix);
        let trigger = super::model_chip::picker_trigger(
            id.clone(),
            crate::components::ActionVariant::Selector,
        )
        .label(current.clone())
        .text_color(cx.hull_theme().text)
        .border_1()
        .border_color(cx.hull_theme().border)
        .accessibility_label(format!("Effort: {current}"))
        .tooltip("Change reasoning effort for this model route")
        .disabled(disabled);
        if disabled {
            return trigger.into_any_element();
        }
        let trigger_focus = self.focus.effort.clone();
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
                        let menu = cx.new(|cx| EffortMenu {
                            focus: cx.focus_handle(),
                            scroll: gpui::ScrollHandle::new(),
                            highlighted: None,
                            effort,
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
