use gpui::{
    Anchor, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, IntoElement, WeakEntity,
    Window, prelude::*, px,
};
use gpui_component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, ThemeStyled as _,
};
use gpui_kit::TestSupportExt as _;
use hull_runtime::{ProviderEffort, RouteId};

use super::{Composer, ComposerEvent};
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT_SM, INLINE_ICON_SIZE, spacing};

const EFFORT_MENU_WIDTH: f32 = 160.0;

fn effort_label(effort: Option<&str>) -> String {
    let mut chars = effort.unwrap_or("default").chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

struct EffortMenu {
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    highlighted: Option<usize>,
    effort: Option<ProviderEffort>,
    levels: Vec<String>,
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
                    .is_some_and(|(current, _, levels)| {
                        *current == route
                            && choice.as_ref().is_none_or(|choice| levels.contains(choice))
                    })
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
        let last = self.levels.len();
        match event.keystroke.key.as_str() {
            "up" => {
                self.highlighted = Some(
                    self.highlighted
                        .map_or(last, |index| index.checked_sub(1).unwrap_or(last)),
                );
                cx.notify();
            }
            "down" => {
                self.highlighted =
                    Some(self.highlighted.map_or(0, |index| (index + 1) % (last + 1)));
                cx.notify();
            }
            "enter" | "space" => {
                if let Some(index) = self.highlighted {
                    let choice = index
                        .checked_sub(1)
                        .and_then(|index| self.levels.get(index))
                        .cloned();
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
        crate::components::composer_menu_shell("effort-menu", cx)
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
                std::iter::once(None)
                    .chain(self.levels.iter().map(|level| Some(level.as_str())))
                    .enumerate()
                    .map(|(index, choice)| {
                        let label = effort_label(choice);
                        let checked = self.effort.as_deref() == choice;
                        let choice = choice.map(str::to_owned);
                        gpui_kit::base::Button::new(("effort-choice", index))
                            .role(gpui::Role::MenuItemRadio)
                            .aria_toggled(checked.into())
                            .accessibility_label(label.clone())
                            .focusable(false)
                            .tab_stop(false)
                            .w_full()
                            .menu_row_style(cx)
                            .px_0()
                            .hover(|row| row.bg(theme.hover))
                            .active(|row| row.bg(theme.selected))
                            .child(
                                crate::components::composer_menu_row(
                                    self.highlighted == Some(index)
                                        && window.last_input_was_keyboard(),
                                    cx,
                                )
                                .justify_between()
                                .when(
                                    self.highlighted == Some(index)
                                        && window.last_input_was_keyboard(),
                                    |row| row.bg(theme.hover),
                                )
                                .child(label)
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
        levels: Vec<String>,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let current = effort_label(effort.as_deref());
        let route = route.clone();
        let composer = cx.weak_entity();
        let disabled = self.status.effort_saving || self.status.sending;
        let id = format!("{}.effort", self.config.id_prefix);
        #[cfg(target_os = "macos")]
        let glass = super::control_glass::enabled(window);
        #[cfg(not(target_os = "macos"))]
        let glass = false;
        let trigger = super::model_chip::picker_trigger(id.clone(), glass)
            .label(current.clone())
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
            .constrain_height(true)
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
                            levels,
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
